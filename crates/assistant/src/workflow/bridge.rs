//! Bounded delivery of durably admitted mail to explicitly authorized invoice workflows.

use std::{path::Path, time::Duration};

use serde::Serialize;

use super::extraction::{LocalExtraction, LocalExtractionError};
use super::model::{Extraction, ExtractionError, ExtractionPort, SystemClock, UntrustedMail};
use super::runtime::{InvoiceRuntime, Outcome};
use crate::dirs::AssistantDirs;
use crate::domain::DomainStore;
use crate::store::{WorkStore, WorkflowMailResult};

const MAX_MAIL_PER_PASS: usize = 32;

#[derive(Debug, Clone, Default, Serialize)]
pub struct BridgeReport {
    pub observed: usize,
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
            self.adapter = Some(LocalExtraction::start(self.dirs.clone())?);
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
    timeout: Duration,
) -> Result<BridgeReport, Box<dyn std::error::Error + Send + Sync>> {
    let mut adapter = LocalAdapter {
        dirs: dirs.clone(),
        adapter: None,
    };
    let result = run_with(&dirs.work_db(), store, timeout, &mut adapter).await;
    if let Some(adapter) = adapter.adapter {
        adapter.close().await;
    }
    result
}

pub(super) async fn run_with<E: Extractor>(
    path: &Path,
    store: &WorkStore,
    timeout: Duration,
    extractor: &mut E,
) -> Result<BridgeReport, Box<dyn std::error::Error + Send + Sync>> {
    let workflows = DomainStore::open(path)?.workflows()?;
    let mut report = BridgeReport::default();
    let mut remaining = MAX_MAIL_PER_PASS;
    for workflow in workflows.into_iter().filter(|w| w.status == "active") {
        let mut runtime = InvoiceRuntime::open(
            path,
            &workflow.id,
            SystemClock,
            Facts(Extraction::Unrelated),
        )?;
        match runtime.admission()? {
            Ok(()) => {}
            Err(refusal) => {
                report
                    .failures
                    .push(format!("workflow {}: {refusal}", workflow.id));
                continue;
            }
        }
        match runtime.resume() {
            Ok(resume) => {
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
        if remaining == 0 {
            continue;
        }
        for pending in store.workflow_pending(&workflow.id, remaining)? {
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
            let mut prepared = InvoiceRuntime::open(path, &workflow.id, SystemClock, facts)?;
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
