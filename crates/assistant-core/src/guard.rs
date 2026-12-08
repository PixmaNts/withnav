//! Pure authorization over a caller-supplied current snapshot.

use crate::execution::Claim;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Holder {
    Persona(String),
    Workflow { id: String, version: u64 },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Grant {
    pub holder: Holder,
    pub resource: String,
    pub action: String,
    pub revoked: bool,
    /// Unix milliseconds. All temporary grants have a date cap; expiry is excluded.
    pub expires_at: Option<i64>,
    pub task: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Request<'a> {
    pub holder: &'a Holder,
    pub resource: &'a str,
    pub action: &'a str,
    pub task: Option<&'a str>,
    /// True if the bound task has ever ended, even if it has since reopened.
    pub task_ever_terminal: bool,
    /// Unix milliseconds, supplied by the transaction's clock.
    pub now: i64,
    /// Product fixed floor, not the storage disk-space floor.
    pub floor_respected: bool,
    pub claim: &'a Claim,
    pub claim_owner: &'a str,
    pub claim_generation: u64,
    /// For a workflow effect, whether its pinned definition declares the actuator.
    pub actuator_declared: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    FixedFloor,
    StaleFence,
    UndeclaredActuator,
    Revoked,
    Expired,
    NoActiveGrant,
}

/// This does not create a permit: the engine must recheck inside its dispatch transaction.
pub fn decide(request: &Request<'_>, grants: &[Grant]) -> Result<(), Refusal> {
    if !request
        .claim
        .permits(request.claim_owner, request.claim_generation, request.now)
    {
        return Err(Refusal::StaleFence);
    }
    if !request.floor_respected {
        return Err(Refusal::FixedFloor);
    }
    if matches!(request.holder, Holder::Workflow { .. }) && !request.actuator_declared {
        return Err(Refusal::UndeclaredActuator);
    }
    let relevant = |grant: &&Grant| {
        &grant.holder == request.holder
            && grant.resource == request.resource
            && (grant.action == request.action
                || (grant.action == "execute" && request.action == "read_outputs"))
            && !(matches!(grant.holder, Holder::Workflow { .. })
                && (grant.task.is_some() || grant.expires_at.is_some()))
            && match &grant.task {
                Some(task) => {
                    grant.expires_at.is_some()
                        && !request.task_ever_terminal
                        && request.task == Some(task.as_str())
                }
                None => true,
            }
    };
    let relevant: Vec<_> = grants.iter().filter(relevant).collect();
    if relevant
        .iter()
        .any(|grant| !grant.revoked && grant.expires_at.is_none_or(|expiry| request.now < expiry))
    {
        Ok(())
    } else if relevant.iter().any(|grant| grant.revoked) {
        Err(Refusal::Revoked)
    } else if relevant
        .iter()
        .any(|grant| grant.expires_at.is_some_and(|expiry| request.now >= expiry))
    {
        Err(Refusal::Expired)
    } else {
        Err(Refusal::NoActiveGrant)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_floor_and_actor_matrix() {
        let holder = Holder::Persona("budget".into());
        let claim = Claim {
            owner: "worker".into(),
            generation: 4,
            expires_at: 200,
        };
        let grant = Grant {
            holder: holder.clone(),
            resource: "mail".into(),
            action: "send".into(),
            revoked: false,
            expires_at: Some(100),
            task: Some("a".into()),
        };
        let mut request = Request {
            holder: &holder,
            resource: "mail",
            action: "send",
            task: Some("a"),
            task_ever_terminal: false,
            now: 99,
            floor_respected: true,
            claim: &claim,
            claim_owner: "worker",
            claim_generation: 4,
            actuator_declared: true,
        };
        assert_eq!(decide(&request, std::slice::from_ref(&grant)), Ok(()));
        request.now = 100;
        assert_eq!(
            decide(&request, std::slice::from_ref(&grant)),
            Err(Refusal::Expired)
        );
        request.now = 99;
        request.task = Some("b");
        assert_eq!(
            decide(&request, std::slice::from_ref(&grant)),
            Err(Refusal::NoActiveGrant)
        );
        request.task = Some("a");
        request.task_ever_terminal = true;
        assert_eq!(
            decide(&request, std::slice::from_ref(&grant)),
            Err(Refusal::NoActiveGrant)
        );
        request.task_ever_terminal = false;
        request.claim_generation = 3;
        assert_eq!(
            decide(&request, std::slice::from_ref(&grant)),
            Err(Refusal::StaleFence)
        );
        request.claim_generation = 4;
        request.floor_respected = false;
        assert_eq!(
            decide(&request, std::slice::from_ref(&grant)),
            Err(Refusal::FixedFloor)
        );
        request.floor_respected = true;
        let workflow = Holder::Workflow {
            id: "invoice".into(),
            version: 2,
        };
        request.holder = &workflow;
        request.actuator_declared = false;
        assert_eq!(
            decide(&request, std::slice::from_ref(&grant)),
            Err(Refusal::UndeclaredActuator)
        );
        request.actuator_declared = true;
        assert_eq!(
            decide(&request, std::slice::from_ref(&grant)),
            Err(Refusal::NoActiveGrant)
        );
        let old = Holder::Workflow {
            id: "invoice".into(),
            version: 1,
        };
        request.holder = &old;
        assert_eq!(decide(&request, &[grant]), Err(Refusal::NoActiveGrant));
    }

    #[test]
    fn revoked_and_uncapped_task_grants_never_allow() {
        let holder = Holder::Persona("budget".into());
        let claim = Claim {
            owner: "worker".into(),
            generation: 1,
            expires_at: 100,
        };
        let mut grant = Grant {
            holder: holder.clone(),
            resource: "mail".into(),
            action: "read".into(),
            revoked: true,
            expires_at: Some(20),
            task: None,
        };
        let request = Request {
            holder: &holder,
            resource: "mail",
            action: "read",
            task: Some("a"),
            task_ever_terminal: false,
            now: 10,
            floor_respected: true,
            claim: &claim,
            claim_owner: "worker",
            claim_generation: 1,
            actuator_declared: false,
        };
        assert_eq!(
            decide(&request, std::slice::from_ref(&grant)),
            Err(Refusal::Revoked)
        );
        grant.revoked = false;
        grant.task = Some("a".into());
        grant.expires_at = None;
        assert_eq!(decide(&request, &[grant]), Err(Refusal::NoActiveGrant));
    }

    #[test]
    fn workflow_version_and_permanent_grants_are_checked() {
        let holder = Holder::Workflow {
            id: "invoice".into(),
            version: 2,
        };
        let old = Holder::Workflow {
            id: "invoice".into(),
            version: 1,
        };
        let claim = Claim {
            owner: "worker".into(),
            generation: 1,
            expires_at: 100,
        };
        let mut grant = Grant {
            holder: holder.clone(),
            resource: "mail".into(),
            action: "send".into(),
            revoked: false,
            expires_at: None,
            task: None,
        };
        let mut request = Request {
            holder: &holder,
            resource: "mail",
            action: "send",
            task: None,
            task_ever_terminal: false,
            now: 10,
            floor_respected: true,
            claim: &claim,
            claim_owner: "worker",
            claim_generation: 1,
            actuator_declared: true,
        };
        assert_eq!(decide(&request, std::slice::from_ref(&grant)), Ok(()));
        request.holder = &old;
        assert_eq!(
            decide(&request, std::slice::from_ref(&grant)),
            Err(Refusal::NoActiveGrant)
        );
        request.holder = &holder;
        grant.expires_at = Some(50);
        assert_eq!(
            decide(&request, std::slice::from_ref(&grant)),
            Err(Refusal::NoActiveGrant)
        );
        request.floor_respected = false;
        request.claim_generation = 2;
        assert_eq!(decide(&request, &[grant]), Err(Refusal::StaleFence));
    }

    #[test]
    fn active_grant_wins_and_execute_includes_outputs() {
        let holder = Holder::Persona("budget".into());
        let claim = Claim {
            owner: "worker".into(),
            generation: 1,
            expires_at: 100,
        };
        let grant = Grant {
            holder: holder.clone(),
            resource: "workflow".into(),
            action: "execute".into(),
            revoked: false,
            expires_at: None,
            task: None,
        };
        let mut revoked = grant.clone();
        revoked.revoked = true;
        let mut request = Request {
            holder: &holder,
            resource: "workflow",
            action: "read_outputs",
            task: None,
            task_ever_terminal: false,
            now: 10,
            floor_respected: true,
            claim: &claim,
            claim_owner: "worker",
            claim_generation: 1,
            actuator_declared: false,
        };
        assert_eq!(decide(&request, &[revoked, grant]), Ok(()));
        request.now = 100;
        assert_eq!(decide(&request, &[]), Err(Refusal::StaleFence));
    }
}
