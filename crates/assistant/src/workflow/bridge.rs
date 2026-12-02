//! Bounded delivery of durably admitted mail to explicitly authorized invoice workflows.

use std::{path::Path, time::Duration};

use serde::Serialize;

use super::definition::RUNTIME_ID;
use super::extraction::{LocalExtraction, LocalExtractionError};
use super::model::{Clock, Extraction, ExtractionError, ExtractionPort, UntrustedMail};
use super::runtime::{InvoiceRuntime, Outcome};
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
            self.adapter = Some(LocalExtraction::start_with_model(
                self.dirs.clone(),
                self.model.as_deref(),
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
    model: Option<&str>,
    timeout: Duration,
) -> Result<BridgeReport, Box<dyn std::error::Error + Send + Sync>> {
    let mut adapter = LocalAdapter {
        dirs: dirs.clone(),
        model: model.map(str::to_owned),
        adapter: None,
    };
    let millis = i64::try_from(now.unix_timestamp_nanos() / 1_000_000)?;
    let result = run_with(&dirs.work_db(), store, millis, timeout, &mut adapter).await;
    if let Some(adapter) = adapter.adapter {
        adapter.close().await;
    }
    result
}

pub(super) async fn run_with<E: Extractor>(
    path: &Path,
    store: &WorkStore,
    now: i64,
    timeout: Duration,
    extractor: &mut E,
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
            let mut prepared = InvoiceRuntime::open(path, &workflow.id, FixedClock(now), facts)?;
            match prepared.observe_authorized(&mail) {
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
