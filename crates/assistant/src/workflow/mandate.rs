//! Effects and the authority to perform them.
//!
//! A persona's free-text `may` list describes it to the owner; it grants nothing. What the
//! invoice runtime may do is the intersection of the persona's typed [`StandingMandate`] and the
//! grant of the workflow version a run is pinned to. Both must name an effect.

use std::collections::BTreeSet;

use rusqlite::{Connection, Transaction};
use serde::{Deserialize, Serialize};

use crate::domain::{self, get, insert, update};

pub(crate) const MANDATE_KIND: &str = "workflow_mandate";

/// A local effect of the invoice workflow. There is deliberately no effect that pays, sends or
/// deletes anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Create a work item.
    CreateItem,
    /// Attach mail evidence (an invoice or a receipt) to an item.
    AttachEvidence,
    /// Schedule a payment reminder.
    ScheduleReminder,
    /// Ask the owner a decision.
    AskOwner,
    /// Record the owner's statement that a bill is paid. Never executes a payment.
    RecordPayment,
}

impl Effect {
    pub const ALL: [Effect; 5] = [
        Effect::CreateItem,
        Effect::AttachEvidence,
        Effect::ScheduleReminder,
        Effect::AskOwner,
        Effect::RecordPayment,
    ];

    /// The workflow-version permission string for this effect.
    pub fn permission(self) -> &'static str {
        match self {
            Effect::CreateItem => "item.create",
            Effect::AttachEvidence => "evidence.attach",
            Effect::ScheduleReminder => "reminder.schedule",
            Effect::AskOwner => "decision.ask",
            Effect::RecordPayment => "item.mark_paid",
        }
    }

    pub fn from_permission(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.permission() == value)
    }

    pub(crate) fn describe(self) -> &'static str {
        match self {
            Effect::CreateItem => "create a work item",
            Effect::AttachEvidence => "attach the mail as evidence",
            Effect::ScheduleReminder => "schedule a payment reminder",
            Effect::AskOwner => "ask you a question",
            Effect::RecordPayment => "record the bill as paid",
        }
    }
}

/// What a persona may do without asking, as typed effects. Stored per persona in `work.db`;
/// a persona without one may do nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandingMandate {
    pub persona_id: String,
    pub effects: BTreeSet<Effect>,
}

impl StandingMandate {
    pub fn none(persona_id: &str) -> Self {
        Self {
            persona_id: persona_id.to_owned(),
            effects: BTreeSet::new(),
        }
    }
}

/// Proof that the owner, authenticated by a surface (the bearer-token API, a verified Telegram
/// owner), stands behind a call. Only this crate can construct one, after authenticating, so no
/// outside caller can grant a mandate, approve a refused effect or record a payment on the
/// owner's behalf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerGrant {
    via: String,
}

impl OwnerGrant {
    /// Call only after the surface `via` authenticated the owner.
    pub(crate) fn authenticated(via: &str) -> Option<Self> {
        (!via.trim().is_empty() && !via.chars().any(char::is_control)).then(|| Self {
            via: via.to_owned(),
        })
    }

    pub fn via(&self) -> &str {
        &self.via
    }
}

/// A stored mandate with the surface the owner granted it from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MandateRecord {
    pub mandate: StandingMandate,
    pub granted_via: String,
    pub granted_at: i64,
}

pub(crate) fn load_mandate(tx: &Connection, persona_id: &str) -> domain::Result<StandingMandate> {
    Ok(get::<MandateRecord>(tx, MANDATE_KIND, persona_id)?
        .map(|(r, _)| r.mandate)
        .unwrap_or_else(|| StandingMandate::none(persona_id)))
}

/// Replaces a persona's typed standing mandate, with its domain event, in one transaction.
/// Requires the authenticated owner.
pub fn set_mandate(
    store: &mut domain::DomainStore,
    owner: &OwnerGrant,
    mandate: &StandingMandate,
    now: i64,
) -> domain::Result<()> {
    store.transact(|tx| set_mandate_in(tx, owner, mandate, now))
}

pub(crate) fn set_mandate_in(
    tx: &Transaction<'_>,
    owner: &OwnerGrant,
    mandate: &StandingMandate,
    now: i64,
) -> domain::Result<()> {
    domain::require(tx, "persona", &mandate.persona_id)?;
    let record = MandateRecord {
        mandate: mandate.clone(),
        granted_via: owner.via.clone(),
        granted_at: now,
    };
    match get::<MandateRecord>(tx, MANDATE_KIND, &mandate.persona_id)? {
        Some((_, rev)) => update(
            tx,
            MANDATE_KIND,
            &mandate.persona_id,
            rev,
            &record,
            "workflow_mandate.updated",
            now,
        ),
        None => insert(tx, MANDATE_KIND, &mandate.persona_id, None, &record, now),
    }
}

pub(crate) const VERSION_GRANT_KIND: &str = "workflow_version_grant";

/// The owner's durable, authenticated grant of one workflow version's exact permission set.
/// A version's `granted` flag is supplied by whoever activates it and proves nothing; the
/// runtime executes a version's effects only when this record exists for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionGrant {
    pub workflow_id: String,
    pub version: i64,
    pub permissions: BTreeSet<String>,
    pub granted_via: String,
    pub granted_at: i64,
}

/// Length-prefixed so no workflow id can collide with another (workflow, version) pair.
fn grant_key(workflow_id: &str, version: i64) -> String {
    format!("{}:{workflow_id}|{version}", workflow_id.len())
}

/// Records the authenticated owner's grant of `version`, whose permissions must be exactly
/// `permissions` (the set the owner was shown). Granting the same set again is a no-op; a
/// different set for an already granted version is refused, since versions are immutable.
pub fn grant_version(
    store: &mut domain::DomainStore,
    owner: &OwnerGrant,
    workflow_id: &str,
    version: i64,
    permissions: &[String],
    now: i64,
) -> domain::Result<()> {
    let shown: BTreeSet<String> = permissions.iter().cloned().collect();
    if shown.len() != permissions.len() {
        return Err(domain::Error::Invalid("granted permissions repeat".into()));
    }
    store.transact(|tx| grant_version_in(tx, owner, workflow_id, version, shown, now))
}

pub(crate) fn grant_version_in(
    tx: &Transaction<'_>,
    owner: &OwnerGrant,
    workflow_id: &str,
    version: i64,
    shown: BTreeSet<String>,
    now: i64,
) -> domain::Result<()> {
    let record =
        domain::list::<domain::WorkflowVersion>(tx, "workflow_version", Some(workflow_id))?
            .into_iter()
            .find(|v| v.version == version)
            .ok_or_else(|| domain::Error::NotFound {
                kind: "workflow_version".into(),
                id: format!("{workflow_id} v{version}"),
            })?;
    let actual: BTreeSet<String> = record
        .permissions
        .ok_or_else(|| {
            domain::Error::Invalid("a legacy version without permissions cannot be granted".into())
        })?
        .into_iter()
        .collect();
    if actual != shown {
        return Err(domain::Error::Invalid(
            "granted permissions differ from the version's permissions".into(),
        ));
    }
    let key = grant_key(workflow_id, version);
    if let Some((existing, _)) = get::<VersionGrant>(tx, VERSION_GRANT_KIND, &key)? {
        return if existing.permissions == shown {
            Ok(())
        } else {
            Err(domain::Error::Stale(
                "version was granted another permission set".into(),
            ))
        };
    }
    let grant = VersionGrant {
        workflow_id: workflow_id.into(),
        version,
        permissions: shown,
        granted_via: owner.via.clone(),
        granted_at: now,
    };
    insert(tx, VERSION_GRANT_KIND, &key, Some(workflow_id), &grant, now)
}

/// Whether the owner durably granted exactly `permissions` for this version.
pub(crate) fn version_granted(
    tx: &Connection,
    workflow_id: &str,
    version: i64,
    permissions: &[String],
) -> domain::Result<bool> {
    let expected: BTreeSet<&String> = permissions.iter().collect();
    Ok(
        get::<VersionGrant>(tx, VERSION_GRANT_KIND, &grant_key(workflow_id, version))?.is_some_and(
            |(g, _)| {
                g.workflow_id == workflow_id
                    && g.version == version
                    && g.permissions.iter().collect::<BTreeSet<_>>() == expected
            },
        ),
    )
}

/// Why an effect was refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Denial {
    pub effect: Effect,
    /// The standing mandate (or the delegating caller) does not include it.
    pub missing_mandate: bool,
    /// The pinned workflow version does not grant it.
    pub missing_grant: bool,
}

/// The effects a run may perform: mandate ∩ grant. Only narrowed, never widened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authority {
    mandate: BTreeSet<Effect>,
    grant: BTreeSet<Effect>,
}

impl Authority {
    pub fn new(mandate: &StandingMandate, grant: &BTreeSet<Effect>) -> Self {
        Self {
            mandate: mandate.effects.clone(),
            grant: grant.clone(),
        }
    }

    pub fn effects(&self) -> BTreeSet<Effect> {
        self.mandate.intersection(&self.grant).copied().collect()
    }

    pub fn permits(&self, effect: Effect) -> Result<(), Denial> {
        let missing_mandate = !self.mandate.contains(&effect);
        let missing_grant = !self.grant.contains(&effect);
        if missing_mandate || missing_grant {
            Err(Denial {
                effect,
                missing_mandate,
                missing_grant,
            })
        } else {
            Ok(())
        }
    }

    /// The authority a callee runs under: the caller's effective effects bound what the
    /// callee's own grant may add, so a call never widens the caller's privileges.
    pub fn delegate(&self, callee_grant: &BTreeSet<Effect>) -> Authority {
        Authority {
            mandate: self.effects(),
            grant: callee_grant.clone(),
        }
    }
}
