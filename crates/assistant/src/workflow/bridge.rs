//! Bounded delivery of durably admitted mail to explicitly authorized invoice workflows.

use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};

use instinct_flow::{BoxFuture, DecisionClient, InputError, InputSource, InputValue};
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use super::definition::RUNTIME_ID;
use super::extraction::{LocalExtraction, LocalExtractionError};
use super::model::{Clock, Extraction, ExtractionError, ExtractionPort, UntrustedMail};
use super::runtime::{InvoiceRuntime, Outcome};
use crate::decision_flows::{self, DecisionFlow, DecisionProposal};
use crate::dirs::AssistantDirs;
use crate::domain::DomainStore;
use crate::store::{WorkStore, WorkflowMailResult};

const MAX_MAIL_PER_PASS: usize = 32;

#[derive(Clone, Copy)]
struct FixedClock(i64);
impl Clock for FixedClock {
    fn now(&self) -> i64 {
        self.0
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct BridgeReport {
    pub observed: usize,
    pub reconciled_runs: usize,
    pub resolved_decisions: usize,
    pub failures: Vec<String>,
}

struct Facts(Extraction);
impl ExtractionPort for Facts {
    fn extract(&self, _: &UntrustedMail) -> Result<Extraction, ExtractionError> {
        Ok(self.0.clone())
    }
}

struct Evidence(BTreeMap<String, InputValue>);

pub(super) fn production_client(dirs: &AssistantDirs) -> Box<dyn DecisionClient> {
    use withnav_harness::provider::assignments::{AssignmentResolver, Layer, LayerAssignment};
    let client = (|| -> anyhow::Result<_> {
        dirs.check_apart_from_withnav()?;
        let settings = withnav_harness::settings::load(&dirs.config_dir)?;
        let models = withnav_harness::provider::config::ModelsConfig::load(&dirs.models_path())?;
        let assignment = match AssignmentResolver::new(&models, &settings)
            .layer_assignment(Layer::Instinct)
            .map_err(anyhow::Error::msg)?
        {
            LayerAssignment::Enabled(assignment) => *assignment,
            LayerAssignment::Disabled(_) => anyhow::bail!("instinct assignment unavailable"),
        };
        withnav_harness::flows::client::WithNavDecisionClient::local(assignment, &dirs.config_dir)
    })();
    match client {
        Ok(client) => Box::new(client),
        Err(_) => {
            tracing::warn!("local instinct unavailable");
            Box::new(withnav_harness::flows::client::UnavailableClient)
        }
    }
}

impl InputSource for Evidence {
    fn collect<'a>(
        &'a self,
        _: &'a [String],
        _: &'a CancellationToken,
        _: Instant,
    ) -> BoxFuture<'a, Result<BTreeMap<String, InputValue>, InputError>> {
        Box::pin(async move { Ok(self.0.clone()) })
    }
}

fn input(name: &str, text: String) -> (String, InputValue) {
    (
        name.into(),
        InputValue {
            value: Some(text.into()),
            cut: false,
            redacted: false,
        },
    )
}

fn mail_evidence(mail: &UntrustedMail) -> String {
    serde_json::json!({"sender": mail.sender, "subject": mail.subject, "body": mail.body})
        .to_string()
}

pub(super) trait Extractor {
    type Output: ExtractionPort;
    async fn extract(
        &mut self,
        mail: &UntrustedMail,
        timeout: Duration,
    ) -> Result<Self::Output, LocalExtractionError>;
}

struct LocalAdapter {
    dirs: AssistantDirs,
    model: Option<String>,
    time_zone: jiff::tz::TimeZone,
    adapter: Option<LocalExtraction>,
}

impl Extractor for LocalAdapter {
    type Output = super::extraction::PreparedExtraction;
    async fn extract(
        &mut self,
        mail: &UntrustedMail,
        timeout: Duration,
    ) -> Result<Self::Output, LocalExtractionError> {
        if self.adapter.is_none() {
            self.adapter = Some(LocalExtraction::start_with_zone(
                self.dirs.clone(),
                self.model.as_deref(),
                self.time_zone.clone(),
            )?);
        }
        self.adapter
            .as_ref()
            .expect("adapter just initialized")
            .extract(mail, timeout)
            .await
    }
}

pub async fn run(
    dirs: &AssistantDirs,
    store: &WorkStore,
    now: time::OffsetDateTime,
    time_zone: &jiff::tz::TimeZone,
    model: Option<&str>,
    timeout: Duration,
) -> Result<BridgeReport, Box<dyn std::error::Error + Send + Sync>> {
    let mut adapter = LocalAdapter {
        dirs: dirs.clone(),
        model: model.map(str::to_owned),
        time_zone: time_zone.clone(),
        adapter: None,
    };
    let millis = i64::try_from(now.unix_timestamp_nanos() / 1_000_000)?;
    let client = production_client(dirs);
    let result = run_with_client(
        &dirs.work_db(),
        store,
        millis,
        timeout,
        &mut adapter,
        client.as_ref(),
    )
    .await;
    if let Some(adapter) = adapter.adapter {
        adapter.close().await;
    }
    result
}

#[cfg(test)]
pub(super) async fn run_with<E: Extractor>(
    path: &Path,
    store: &WorkStore,
    now: i64,
    timeout: Duration,
    extractor: &mut E,
) -> Result<BridgeReport, Box<dyn std::error::Error + Send + Sync>> {
    run_with_client(path, store, now, timeout, extractor, &TestClient).await
}

#[cfg(test)]
struct TestClient;

#[cfg(test)]
impl DecisionClient for TestClient {
    fn capabilities(&self) -> instinct_flow::Capabilities {
        instinct_flow::Capabilities { images: false }
    }
    fn identity(&self) -> instinct_flow::ClientIdentity {
        instinct_flow::ClientIdentity {
            model: "scripted".into(),
            variant: None,
        }
    }
    fn decide<'a>(
        &'a self,
        _: instinct_flow::protocol::DecisionRequest<'a>,
        _: &'a CancellationToken,
        _: Instant,
    ) -> BoxFuture<
        'a,
        Result<instinct_flow::protocol::DecisionResponse, instinct_flow::DecisionError>,
    > {
        Box::pin(async {
            Ok(instinct_flow::protocol::DecisionResponse {
                answers: BTreeMap::from([(
                    "assess".into(),
                    instinct_flow::protocol::Answer::Noul { noul: 1.0 },
                )]),
                usage: None,
            })
        })
    }
}

pub(super) async fn run_with_client<E: Extractor>(
    path: &Path,
    store: &WorkStore,
    now: i64,
    timeout: Duration,
    extractor: &mut E,
    client: &dyn DecisionClient,
) -> Result<BridgeReport, Box<dyn std::error::Error + Send + Sync>> {
    let domain = DomainStore::open(path)?;
    let mut workflows = domain.workflows()?;
    let mut order = std::collections::HashMap::new();
    for workflow in &workflows {
        order.insert(
            workflow.id.clone(),
            store.workflow_last_attempt(&workflow.id)?,
        );
    }
    workflows.sort_by(|a, b| (order[&a.id], &a.id).cmp(&(order[&b.id], &b.id)));
    let mut report = BridgeReport::default();
    let mut remaining = MAX_MAIL_PER_PASS;
    for workflow in workflows {
        let mut runtime = InvoiceRuntime::open(
            path,
            &workflow.id,
            FixedClock(now),
            Facts(Extraction::Unrelated),
        )?;
        if runtime.has_continuations()? {
            match runtime.resume() {
                Ok(resume) => {
                    report.reconciled_runs += resume.reconciled_runs.len();
                    report.resolved_decisions += resume.resolved_decisions.len();
                    for (id, error) in resume.failed {
                        report
                            .failures
                            .push(format!("workflow {} record {id}: {error}", workflow.id));
                    }
                    for id in resume.unmanaged_runs {
                        report
                            .failures
                            .push(format!("workflow {} unmanaged run {id}", workflow.id));
                    }
                }
                Err(error) => report
                    .failures
                    .push(format!("workflow {} resume: {error}", workflow.id)),
            }
        }
        if workflow.status != "active" {
            continue;
        }
        let versions = domain.workflow_versions(&workflow.id)?;
        let current = versions
            .iter()
            .find(|v| Some(v.version) == workflow.current_version);
        let is_invoice = current.is_some_and(|v| {
            v.definition
                .get("runtime")
                .and_then(serde_json::Value::as_str)
                == Some(RUNTIME_ID)
                || v.definition_text
                    .as_ref()
                    .and_then(|t| t.parse::<toml::Table>().ok())
                    .and_then(|t| {
                        t.get("runtime")
                            .and_then(toml::Value::as_str)
                            .map(str::to_owned)
                    })
                    .as_deref()
                    == Some(RUNTIME_ID)
        });
        if !is_invoice {
            continue;
        }
        match runtime.admission()? {
            Ok(()) => {}
            Err(refusal) => {
                report
                    .failures
                    .push(format!("workflow {}: {refusal}", workflow.id));
                continue;
            }
        }
        if remaining == 0 {
            continue;
        }
        for pending in store.workflow_pending(&workflow.id, remaining.min(1))? {
            remaining -= 1;
            let mail = UntrustedMail::from_mail(&pending.source, &pending.mail);
            match runtime.observed(&mail) {
                Ok(Some(observed)) => {
                    if let Outcome::Unchecked { ref reason } = observed.outcome {
                        let Some(generation) = runtime.unchecked_generation(&mail)? else {
                            continue;
                        };
                        if !runtime.retry_unchecked(&mail, reason, &generation)? {
                            continue;
                        }
                        // A reopened legacy observation stays pending until a new observation
                        // commits; another worker may have changed its delivery state meanwhile.
                        store.workflow_result(
                            &workflow.id,
                            &pending,
                            WorkflowMailResult::Unavailable,
                        )?;
                    } else {
                        if let Outcome::Blocked { refusal } = &observed.outcome {
                            report.failures.push(format!(
                                "workflow {} mail {}/{}: {refusal}",
                                workflow.id, mail.source, mail.message_id
                            ));
                        }
                        let result = if matches!(observed.outcome, Outcome::Blocked { .. }) {
                            WorkflowMailResult::Blocked
                        } else {
                            WorkflowMailResult::Done
                        };
                        store.workflow_result(&workflow.id, &pending, result)?;
                        continue;
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    store.workflow_result(&workflow.id, &pending, WorkflowMailResult::Invalid)?;
                    report
                        .failures
                        .push(format!("workflow {}: {error}", workflow.id));
                    continue;
                }
            }
            // A concurrent pause or grant change must stop extraction as well as effects.
            if let Err(refusal) = runtime.admission()? {
                report
                    .failures
                    .push(format!("workflow {}: {refusal}", workflow.id));
                break;
            }
            let facts = match extractor.extract(&mail, timeout).await {
                Ok(facts) => facts,
                Err(LocalExtractionError::Invalid(_)) => {
                    if let Some(observed) = runtime.observed(&mail)? {
                        let result = if matches!(observed.outcome, Outcome::Blocked { .. }) {
                            WorkflowMailResult::Blocked
                        } else {
                            WorkflowMailResult::Done
                        };
                        store.workflow_result(&workflow.id, &pending, result)?;
                        continue;
                    }
                    store.workflow_result(&workflow.id, &pending, WorkflowMailResult::Invalid)?;
                    report.failures.push(format!(
                        "workflow {} mail {}/{}: invalid extraction",
                        workflow.id, mail.source, mail.message_id
                    ));
                    continue;
                }
                Err(LocalExtractionError::Unavailable(_)) => {
                    store.workflow_result(
                        &workflow.id,
                        &pending,
                        WorkflowMailResult::Unavailable,
                    )?;
                    report.failures.push(format!(
                        "workflow {} mail {}/{}: local extraction unavailable",
                        workflow.id, mail.source, mail.message_id
                    ));
                    break;
                }
            };
            if let Err(refusal) = runtime.admission()? {
                report
                    .failures
                    .push(format!("workflow {}: {refusal}", workflow.id));
                continue;
            }
            let extraction = match facts.extract(&mail) {
                Ok(extraction) if extraction.validate().is_ok() => extraction,
                _ => {
                    store.workflow_result(&workflow.id, &pending, WorkflowMailResult::Invalid)?;
                    report.failures.push(format!(
                        "workflow {} mail {}/{}: invalid extraction",
                        workflow.id, mail.source, mail.message_id
                    ));
                    continue;
                }
            };
            let cancel = CancellationToken::new();
            let deadline = Instant::now() + timeout;
            let evidence = mail_evidence(&mail);
            let mut receipt_candidate = None;
            let decision = match &extraction {
                Extraction::Invoice(_) | Extraction::Unrelated => {
                    let inputs = Evidence(BTreeMap::from([input("mail.evidence", evidence)]));
                    match decision_flows::evaluate(
                        DecisionFlow::InvoiceClassification,
                        &inputs,
                        client,
                        deadline,
                        &cancel,
                    )
                    .await
                    {
                        Ok(DecisionProposal::Invoice)
                            if matches!(extraction, Extraction::Invoice(_)) =>
                        {
                            Ok(())
                        }
                        Ok(DecisionProposal::NoInvoiceProposal) => {
                            let observed = runtime.record_negative(&mail)?;
                            if !matches!(observed.outcome, Outcome::Blocked { .. }) {
                                store.workflow_result(
                                    &workflow.id,
                                    &pending,
                                    WorkflowMailResult::Done,
                                )?;
                            }
                            continue;
                        }
                        Ok(DecisionProposal::InvoiceUncertain) => {
                            let invoice = match &extraction {
                                Extraction::Invoice(facts) => Some(facts.clone()),
                                _ => None,
                            };
                            let observed = runtime.record_classification_review(&mail, invoice)?;
                            if matches!(observed.outcome, Outcome::Blocked { .. }) {
                                report.failures.push(format!(
                                    "workflow {} cannot ask about uncertain classification",
                                    workflow.id
                                ));
                            } else {
                                store.workflow_result(
                                    &workflow.id,
                                    &pending,
                                    WorkflowMailResult::Done,
                                )?;
                                if !observed.duplicate {
                                    report.observed += 1;
                                }
                            }
                            continue;
                        }
                        Ok(DecisionProposal::Invoice) => {
                            Err("invoice extraction and classification disagree")
                        }
                        Ok(_) => Err("invalid invoice classification"),
                        Err(_) => Err("invoice classification unavailable"),
                    }
                }
                Extraction::Receipt(receipt) => {
                    receipt_candidate = runtime.receipt_candidate(receipt)?;
                    if let Some(candidate) = &receipt_candidate {
                        let inputs = Evidence(BTreeMap::from([
                            input("receipt.evidence", evidence),
                            input("invoice.evidence", candidate.evidence.clone()),
                        ]));
                        match decision_flows::evaluate(
                            DecisionFlow::ReceiptMatching,
                            &inputs,
                            client,
                            deadline,
                            &cancel,
                        )
                        .await
                        {
                            Ok(DecisionProposal::ReceiptMatch) => Ok(()),
                            Ok(DecisionProposal::NoReceiptMatchProposal) => {
                                let observed =
                                    runtime.record_receipt_review(&mail, receipt, candidate)?;
                                if matches!(observed.outcome, Outcome::Blocked { .. }) {
                                    report.failures.push(format!(
                                        "workflow {} cannot ask about receipt match",
                                        workflow.id
                                    ));
                                } else {
                                    store.workflow_result(
                                        &workflow.id,
                                        &pending,
                                        WorkflowMailResult::Done,
                                    )?;
                                    if !observed.duplicate {
                                        report.observed += 1;
                                    }
                                }
                                continue;
                            }
                            Ok(_) => Err("invalid receipt classification"),
                            Err(_) => Err("receipt matching unavailable"),
                        }
                    } else {
                        Ok(())
                    }
                }
            };
            if let Err(reason) = decision {
                // Every engine failure is retryable, including timeout, bad provider answers,
                // cancellation and incomplete evidence. Only a completed negative is terminal.
                // workflow_result rechecks a concurrent committed observation under its write lock.
                store.workflow_result(
                    &workflow.id,
                    &pending,
                    WorkflowMailResult::DecisionUnavailable,
                )?;
                report.failures.push(format!(
                    "workflow {} mail {}/{}: unchecked: {reason}",
                    workflow.id, mail.source, mail.message_id,
                ));
                continue;
            }
            let mut prepared =
                InvoiceRuntime::open(path, &workflow.id, FixedClock(now), Facts(extraction))?;
            match prepared.observe_decided(&mail, receipt_candidate.as_ref()) {
                Ok(observed) => match observed.outcome {
                    Outcome::Blocked { refusal } => {
                        if prepared.observed(&mail)?.is_some() {
                            store.workflow_result(
                                &workflow.id,
                                &pending,
                                WorkflowMailResult::Blocked,
                            )?;
                        }
                        report
                            .failures
                            .push(format!("workflow {}: {refusal}", workflow.id));
                    }
                    other => {
                        if let Outcome::InvoiceTracked { denied, .. } = &other {
                            for denial in denied {
                                report.failures.push(format!(
                                    "workflow {} mail {}/{}: not authorised to {}",
                                    workflow.id,
                                    mail.source,
                                    mail.message_id,
                                    denial.effect.describe()
                                ));
                            }
                        }
                        store.workflow_result(&workflow.id, &pending, WorkflowMailResult::Done)?;
                        if !observed.duplicate {
                            report.observed += 1;
                        }
                    }
                },
                Err(super::runtime::WorkflowError::InvalidExtraction(_)) => {
                    store.workflow_result(&workflow.id, &pending, WorkflowMailResult::Invalid)?;
                    report.failures.push(format!(
                        "workflow {} mail {}/{}: invalid extraction",
                        workflow.id, mail.source, mail.message_id
                    ));
                }
                Err(error) => report
                    .failures
                    .push(format!("workflow {}: {error}", workflow.id)),
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod client_tests {
    use super::*;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    #[tokio::test]
    async fn configured_instinct_is_snapshotted_and_only_contacts_numeric_loopback() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/systemone"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({"answers":{"assess":{"type":"noul","noul":0.98}}}),
            ))
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(&tmp.path().join("home")).unwrap();
        dirs.create().unwrap();
        std::fs::write(dirs.models_path(), serde_json::json!({"providers":{"fake":{"base_url":format!("{}/v1",server.uri())}},"models":{"fake/judge":{"provider":"fake","model":"judge","api":"systemone"}}}).to_string()).unwrap();
        std::fs::write(
            dirs.config_dir.join("config.json"),
            serde_json::json!({"layers":{"instinct":"fake/judge"}}).to_string(),
        )
        .unwrap();
        withnav_harness::provider::auth::set_key(&dirs.config_dir, "fake", "fake").unwrap();
        let models =
            withnav_harness::provider::config::ModelsConfig::load(&dirs.models_path()).unwrap();
        let settings = withnav_harness::settings::load(&dirs.config_dir).unwrap();
        let resolved =
            withnav_harness::provider::assignments::AssignmentResolver::new(&models, &settings)
                .layer_assignment(withnav_harness::provider::assignments::Layer::Instinct)
                .unwrap();
        assert!(
            matches!(
                resolved,
                withnav_harness::provider::assignments::LayerAssignment::Enabled(_)
            ),
            "{resolved:?}"
        );
        let client = production_client(&dirs);
        assert_ne!(
            client.identity().model,
            "unavailable",
            "local fixture configuration must resolve"
        );
        std::fs::write(dirs.config_dir.join("config.json"), "not json").unwrap();
        let inputs = Evidence(BTreeMap::from([input(
            "mail.evidence",
            "invoice 123".into(),
        )]));
        assert_eq!(
            decision_flows::evaluate(
                DecisionFlow::InvoiceClassification,
                &inputs,
                client.as_ref(),
                Instant::now() + Duration::from_secs(2),
                &CancellationToken::new()
            )
            .await,
            Ok(DecisionProposal::Invoice)
        );
        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["model"], "judge");
        assert!(body["state"].as_str().unwrap().contains("invoice 123"));
    }

    #[tokio::test]
    async fn nonlocal_instinct_is_unavailable_before_any_model_request() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(&tmp.path().join("home")).unwrap();
        dirs.create().unwrap();
        std::fs::write(dirs.models_path(), serde_json::json!({"providers":{"fake":{"base_url":"http://example.invalid/v1"}},"models":{"fake/judge":{"provider":"fake","model":"judge","api":"systemone"}}}).to_string()).unwrap();
        std::fs::write(
            dirs.config_dir.join("config.json"),
            serde_json::json!({"layers":{"instinct":"fake/judge"}}).to_string(),
        )
        .unwrap();
        withnav_harness::provider::auth::set_key(&dirs.config_dir, "fake", "fake").unwrap();
        let client = production_client(&dirs);
        assert_eq!(client.identity().model, "unavailable");
    }
}
