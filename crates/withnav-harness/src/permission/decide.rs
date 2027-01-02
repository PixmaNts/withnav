//! The order in which yolo, the fixed floor, rules, bypass and the permission flow decide a tool call.
//!
//! ADR 0015 ("Decision order") states this order authoritatively; the step comments in `run` follow
//! the execution order and point back to it, as do `ARCHITECTURE.md` and the book's permissions page.
//!
//! [`decide`] reads rules and asks the permission flows through
//! [`PermissionFlows`]; it runs no tool and writes no decision. The flows are
//! a trait so that the caller wires in the real flow runtime and this module
//! knows nothing about flows.

use std::path::{Path, PathBuf};

use futures::future::BoxFuture;
use serde_json::{Value, json};

use super::{
    danger,
    floor::{self, Floor, FloorContext, resolve_path},
    rules::{Effect, Rule, RuleFilter, RuleScope, literal},
    shell::ShellCommand,
    store::{Error, PermissionStore},
};
pub use crate::agent::flow_hook::ProtectedCheck;
use crate::provider::ToolCall;

/// Identical consecutive calls in one turn that count as a loop.
pub const DOOM_LOOP_THRESHOLD: usize = 3;
/// The same call this many times in a row counts as a loop whatever it brings back: a clock in
/// the result must not hide one.
pub const DOOM_LOOP_CEILING: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Yolo,
    Bypass,
    Normal,
    /// This tool requires the Captain's decision on the exact call.
    Asked,
    /// The call is on a list the Captain accepted (an approved workflow or app), or its tool
    /// changes and sends nothing ([`crate::tools::Approval::Unasked`]): it runs unless a written
    /// rule asks or denies. A `Normal` call whose flows never answer is the other
    /// frame outside a conversation: only a written rule lets it run.
    Listed,
    /// The host lets every call run but the dangerous ones ([`danger`]); written rules, the
    /// floor and the loop check still apply. `attended`: someone is there to answer.
    /// `harmless`: the tool changes nothing, or is the host's own.
    Guarded {
        attended: bool,
        harmless: bool,
    },
}

/// The rules' answer for a call that no `deny` stopped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RuleResult {
    Allow,
    Ask,
    #[default]
    NoRule,
}

/// What the permission flows are asked about.
#[derive(Debug)]
pub struct FlowQuery<'a> {
    pub rule: RuleResult,
    pub matched: Option<&'a Rule>,
    /// `Protected` when the call writes WithNav's own configuration or database.
    pub floor: &'a Floor,
    /// The protected check's answer once it was asked; the flow never asks it again.
    pub protected_check: Option<ProtectedCheck>,
}

/// The aggregate answer of the permission flows on the `tool.pre_call` trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowAnswer {
    Allow,
    AskCaptain,
    Deny,
    /// The flows failed or had nothing to say: the rule's result applies.
    ApplyRule,
}

impl FlowAnswer {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::AskCaptain => "ask_captain",
            Self::Deny => "deny",
            Self::ApplyRule => "apply_rule",
        }
    }
}

/// The two questions the decision path puts to the flow side. They are kept
/// apart: a flow's `Allow` never stands in for the protected check, which only
/// the compiled-in node of the built-in flow can answer.
pub trait PermissionFlows: Send + Sync {
    /// The aggregate verdict of the permission flows (`permission_pre_call`).
    fn flow<'a>(&'a self, query: &'a FlowQuery<'a>) -> BoxFuture<'a, FlowAnswer>;
    /// Whether the Captain's own messages ask for a protected write. `Unavailable`
    /// when the built-in flow is disabled or the check failed.
    fn protected_check<'a>(&'a self, query: &'a FlowQuery<'a>) -> BoxFuture<'a, ProtectedCheck>;
    /// [`Self::protected_check`] with the run that answered it, kept in the
    /// decision so that a refused protected write can be explained.
    fn protected_check_traced<'a>(
        &'a self,
        query: &'a FlowQuery<'a>,
    ) -> BoxFuture<'a, (ProtectedCheck, Option<crate::agent::flow_hook::RunScores>)> {
        Box::pin(async move { (self.protected_check(query).await, None) })
    }
}

pub struct Input<'a> {
    pub control: Control,
    pub call: &'a ToolCall,
    /// The split commands of a `bash` call; empty for other tools.
    pub commands: &'a [ShellCommand],
    pub cx: &'a FloorContext,
    /// None when the session cannot open its permission database. No rule is
    /// consulted, bypass is disabled, and no reusable approval is proposed.
    pub store: Option<&'a PermissionStore>,
    pub agent: &'a str,
    /// The agent that started this one, for a helper: a written `deny` or `ask` that binds it
    /// binds the helper too.
    pub caller: Option<&'a str>,
    /// Identical consecutive calls in this turn, this one included; see [`DoomTracker`].
    pub repeats: usize,
    /// The Captain validated the exact content this call admits (a skill):
    /// with no rule it counts as allowed; `deny` and `ask` rules still apply.
    pub validated: bool,
    /// The target a host's gate bound this file call to before its decision: the rules are
    /// looked up, the free read and temporary write judged and the "Always" rules proposed for
    /// it instead of resolving `call`'s path again. The floor still reads `call`'s spelling.
    /// `None` resolves the path, as WithNav always does.
    pub bound: Option<&'a Path>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovedBy {
    Yolo,
    Rule,
    Bypass,
    Flow,
    /// The Captain validated this exact content and no rule applies to it.
    Validation,
    /// A guarded call with nothing dangerous in it and no rule to name.
    Unflagged,
}

impl ApprovedBy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Yolo => "yolo",
            Self::Rule => "rule",
            Self::Bypass => "bypass",
            Self::Flow => "flow",
            Self::Validation => "validation",
            Self::Unflagged => "unflagged",
        }
    }
}

/// The rule an "Always" answer would save.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RuleProposal {
    pub action: String,
    pub resource: String,
    pub scope: RuleScope,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Run {
        approved_by: ApprovedBy,
    },
    Deny {
        /// `None` when the permission flow denied.
        rule: Option<Rule>,
        message: String,
    },
    AskCaptain {
        reason: String,
        /// Empty when "Always" must not be offered.
        always: Vec<RuleProposal>,
    },
}

/// What the decision table records besides the verdict.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Trace {
    pub rule_id: Option<i64>,
    pub effect: Option<Effect>,
    pub flow_verdict: Option<&'static str>,
    pub protected_check: Option<ProtectedCheck>,
    /// The run that answered the protected check and its score, when one ran.
    pub protected_run: Option<crate::agent::flow_hook::RunScores>,
    /// The permission flow runs that answered, filled in by the caller.
    pub flow_runs: Vec<crate::agent::flow_hook::PermissionFlowAnswer>,
    pub command_matches: Value,
    pub floor: Option<String>,
    /// Why a guarded call needs someone's answer: a rule that asks, or what is dangerous in it.
    pub needs: Option<String>,
    pub doom_loop: bool,
    /// Nothing decided this call: a read inside the readable roots, which no
    /// rule, floor, bypass, flow or Captain answered. The table records the
    /// decisions that were made, not the plain invocations of the tools, so such
    /// a call writes no row.
    pub unconstrained: bool,
    /// The rules could not be read: no rule, flow or bypass was consulted.
    pub unreadable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    pub verdict: Verdict,
    pub trace: Trace,
}

/// Counts identical consecutive calls (same tool, identical arguments) in one turn. For a tool
/// that says so ([`crate::tools::Tool::repeat_is_progress`]), a call that brings another result
/// is work in progress and does not count, below [`DOOM_LOOP_CEILING`].
#[derive(Debug, Default)]
pub struct DoomTracker {
    last: Option<LastCall>,
}

#[derive(Debug)]
struct LastCall {
    id: String,
    name: String,
    args: Value,
    /// Its calls in a row, this one included.
    total: usize,
    /// What was last returned for it.
    count: usize,
    /// The latest result read; the inner `None` is a call that left none.
    result: Option<Option<String>>,
}

impl DoomTracker {
    /// Records the next call of the turn and returns how many identical calls end here.
    /// `progresses` is the tool's word on this call; `result_of` gives a settled call's result.
    pub fn observe(
        &mut self,
        call: &ToolCall,
        progresses: bool,
        result_of: impl FnOnce(&str) -> Option<String>,
    ) -> usize {
        let Some(last) = self
            .last
            .as_mut()
            .filter(|last| last.name == call.name && last.args == call.args)
        else {
            self.last = Some(LastCall {
                id: call.id.clone(),
                name: call.name.clone(),
                args: call.args.clone(),
                total: 1,
                count: 1,
                result: None,
            });
            return 1;
        };
        last.total += 1;
        let result = Some(result_of(&last.id));
        let moved = last.result.is_some() && last.result != result;
        last.result = result;
        last.id = call.id.clone();
        // Once a loop is seen it stays one until another call: the refusal of a call is a new
        // result too, and must not let the next one through.
        let alike = if !progresses || last.total >= DOOM_LOOP_CEILING {
            last.total
        } else if moved && last.count < DOOM_LOOP_THRESHOLD {
            2
        } else {
            last.count + 1
        };
        // The question says how many times the call was made, those that progressed included.
        last.count = if alike >= DOOM_LOOP_THRESHOLD {
            last.total
        } else {
            alike
        };
        last.count
    }

    pub fn new_turn(&mut self) {
        *self = Self::default();
    }
}

/// Everything a decision reads from the permission database and the file
/// system, gathered by [`lookup`] before any flow is asked.
pub struct Lookup {
    floor: Floor,
    free_read: bool,
    /// A native write inside a temporary directory: it runs once no rule
    /// stops or asks about it.
    temp_write: bool,
    rules: Evaluation,
    /// Empty but under [`Control::Guarded`].
    guard: Guard,
    /// The rule for a loop, read only when the call repeats enough and no
    /// written deny stops it. Its failure is kept apart: it only matters at
    /// the loop check, after the deny and the floor.
    doom: Result<Option<Rule>, Error>,
}

impl Lookup {
    /// The written rule that settles the call, when one matches it.
    pub fn rule(&self) -> Option<&Rule> {
        self.rules.deny.as_ref().or(self.rules.rule.as_ref())
    }

    /// Whether a written `deny` rule, or a catastrophe, stops the call.
    pub fn denied(&self) -> bool {
        self.rules.deny.is_some() || self.guard.deny.is_some() || self.guard.refused.is_some()
    }

    /// Whether a call the parallel review allowed may still run as the question left it: no
    /// floor, no written `deny` (a loop's included) and the same matching rule as when the
    /// question was raised. Anything else sends the call back through the whole decision, so a
    /// deny rule written while the review ran still stops it.
    pub fn unchanged_since_question(&self, rule_id: Option<i64>) -> bool {
        self.floor == Floor::None
            && !self.denied()
            && self.rules.rule.as_ref().map(|rule| rule.id) == rule_id
            && !matches!(&self.doom, Ok(Some(rule)) if rule.effect == Effect::Deny)
            && self.doom.is_ok()
    }
}

/// Reads what deciding `input` needs. Blocking: the database may wait up to
/// its busy timeout on another connection's write, so async callers run this
/// on the blocking pool.
pub fn lookup(input: &Input<'_>) -> Result<Lookup, Error> {
    if input.control == Control::Yolo {
        return Ok(Lookup {
            floor: Floor::None,
            free_read: false,
            temp_write: false,
            rules: Evaluation::default(),
            guard: Guard::default(),
            doom: Ok(None),
        });
    }
    // A list is consent only beside the rules that could refuse the call.
    if input.control == Control::Listed && input.store.is_none() {
        return Err(Error::Invalid("the rule table cannot be opened".into()));
    }
    let floor = match input.control {
        Control::Guarded { .. } => {
            let cx = FloorContext {
                skip_empty_words: true,
                ..input.cx.clone()
            };
            floor::check(input.call, input.commands, &cx)
        }
        _ => floor::check(input.call, input.commands, input.cx),
    };
    let free_read = input.store.is_some() && floor == Floor::None && reads_inside_roots(input);
    let temp_write = input.store.is_some() && floor == Floor::None && writes_inside_temp(input);
    // A guarded host and an accepted list read the written rules for a read inside the roots too.
    let ruled = matches!(input.control, Control::Guarded { .. } | Control::Listed);
    let rules = if free_read && !ruled {
        Evaluation::default()
    } else {
        evaluate(input)?
    };
    let guard = match input.control {
        Control::Guarded { harmless, .. } => guard(input, harmless)?,
        _ => Guard::default(),
    };
    let doom = if input.repeats >= DOOM_LOOP_THRESHOLD && rules.deny.is_none() {
        input
            .store
            .map(|store| {
                store.matching(
                    "doom_loop",
                    &input.call.name,
                    &input.cx.workspace,
                    input.agent,
                )
            })
            .transpose()
            .map(Option::flatten)
    } else {
        Ok(None)
    };
    Ok(Lookup {
        floor,
        free_read,
        temp_write,
        rules,
        guard,
        doom,
    })
}

/// What a guarded call puts at risk, less what an "Always" already lets through.
#[derive(Default)]
struct Guard {
    /// A catastrophe.
    refused: Option<&'static str>,
    /// A written `deny` of a category.
    deny: Option<Rule>,
    /// The "Always" rules of what is dangerous and not yet allowed.
    left: Vec<RuleProposal>,
    /// The rule that let a category through.
    allowed: Option<i64>,
}

fn guard(input: &Input<'_>, harmless: bool) -> Result<Guard, Error> {
    let tool = input.call.name.as_str();
    let found = match tool {
        "bash" => danger::classify(
            input.call.args["command"].as_str().unwrap_or_default(),
            input.cx,
        ),
        "write" | "edit" => {
            let bound = input.bound.map(Path::to_string_lossy);
            let sensitive = [path_argument(input.call), bound.as_deref()]
                .into_iter()
                .flatten()
                .any(|path| danger::sensitive_file(path, input.cx));
            danger::Dangers {
                categories: sensitive
                    .then_some(danger::Category::SensitiveFiles)
                    .into_iter()
                    .collect(),
                ..Default::default()
            }
        }
        _ => Default::default(),
    };
    let mut guard = Guard {
        refused: found.refused,
        ..Guard::default()
    };
    let always = |action: &str, resource: &str| RuleProposal {
        action: action.to_owned(),
        resource: resource.to_owned(),
        scope: RuleScope::Global,
    };
    for category in found.categories {
        let name = category.name();
        let rule = input.store.map_or(Ok(None), |store| {
            store.matching("danger", name, &input.cx.workspace, input.agent)
        })?;
        match rule {
            Some(rule) if rule.effect == Effect::Allow => guard.allowed = Some(rule.id),
            Some(rule) if rule.effect == Effect::Deny => guard.deny = Some(rule),
            _ => guard.left.push(always("danger", name)),
        }
    }
    // A server's tool that may change something is a category of its own.
    if tool.starts_with("mcp__") && !harmless {
        guard.left.push(always(tool, "*"));
    }
    Ok(guard)
}

/// Decide one tool call, reading the rules on the calling thread.
#[cfg(test)]
pub async fn decide(input: &Input<'_>, flows: &dyn PermissionFlows) -> Decision {
    decide_with(input, lookup(input), flows).await
}

/// Decide one tool call from what [`lookup`] read; nothing else is touched.
/// A rule lookup that failed asks the Captain, whatever the control level but yolo.
pub async fn decide_with(
    input: &Input<'_>,
    lookup: Result<Lookup, Error>,
    flows: &dyn PermissionFlows,
) -> Decision {
    match lookup {
        Ok(lookup) => run(input, lookup, flows).await,
        Err(error) => unreadable(error),
    }
}

fn unreadable(error: Error) -> Decision {
    Decision {
        verdict: Verdict::AskCaptain {
            reason: format!("the permission rules could not be read: {error}"),
            always: Vec::new(),
        },
        trace: Trace {
            unreadable: true,
            ..Trace::default()
        },
    }
}

async fn run(input: &Input<'_>, lookup: Lookup, flows: &dyn PermissionFlows) -> Decision {
    let Lookup {
        floor,
        free_read,
        temp_write,
        rules,
        guard,
        doom,
    } = lookup;
    let mut trace = Trace::default();
    let run = |approved_by, trace| Decision {
        verdict: Verdict::Run { approved_by },
        trace,
    };
    let ask = |reason: String, always, trace| Decision {
        verdict: Verdict::AskCaptain { reason, always },
        trace,
    };

    // The order of the steps below is the one ADR 0015 ("Decision order") states; this comment block
    // only numbers the branches as `run` executes them.
    // 1. Yolo checks nothing.
    if input.control == Control::Yolo {
        return run(ApprovedBy::Yolo, trace);
    }

    // 2. A written `deny` rule stops the call before anything can ask about it.
    trace.command_matches = rules.matches.clone();
    trace.rule_id = rules.rule.as_ref().map(|rule| rule.id);
    trace.effect = rules.rule.as_ref().map(|rule| rule.effect);
    if let Some(rule) = rules.deny.or(guard.deny) {
        trace.rule_id = Some(rule.id);
        trace.effect = Some(Effect::Deny);
        let message = format!(
            "denied by the permission rule {} {}",
            rule.action, rule.resource
        );
        return Decision {
            verdict: Verdict::Deny {
                rule: Some(rule),
                message,
            },
            trace,
        };
    }

    if let Some(what) = guard.refused {
        trace.floor = Some(format!("catastrophe: {what}"));
        return Decision {
            verdict: Verdict::Deny {
                rule: None,
                message: format!("refused: {what} is never run"),
            },
            trace,
        };
    }

    // 3. The fixed floor (`floor`): a credential, or a path that cannot be
    // resolved the way execution would resolve it, asks and nothing can allow it.
    match &floor {
        Floor::Credential(target) => {
            trace.floor = Some(format!("credential: {target}"));
            return ask(
                format!("{target} is a credential; WithNav always asks before touching one"),
                Vec::new(),
                trace,
            );
        }
        Floor::Unresolved(target) => {
            trace.floor = Some(format!("unresolved: {target}"));
            return ask(
                format!("{target} cannot be resolved, so WithNav cannot tell what it names"),
                Vec::new(),
                trace,
            );
        }
        Floor::Protected(target) => trace.floor = Some(format!("protected: {target}")),
        Floor::NamesProtected(target) => trace.floor = Some(format!("names protected: {target}")),
        Floor::None => {}
    }

    if input.control == Control::Asked {
        return ask("this call needs your approval".into(), Vec::new(), trace);
    }

    // 4. The protected check: a write to WithNav's own configuration, database or
    // global flows folder needs it, and only it: rules, bypass and a generic
    // flow allow never stand in for it, and it is never saved as a rule. It is
    // asked after the deny and the floor above and before anything can run it.
    // A command that only names a protected file goes through the same check:
    // its question also accepts a call that only reads WithNav's files.
    if let Floor::Protected(target) | Floor::NamesProtected(target) = &floor {
        let query = FlowQuery {
            rule: rules.result,
            matched: rules.rule.as_ref(),
            floor: &floor,
            protected_check: None,
        };
        let (check, run) = flows.protected_check_traced(&query).await;
        trace.protected_check = Some(check);
        trace.protected_run = run;
        if check != ProtectedCheck::Passed {
            return ask(
                match &floor {
                    Floor::NamesProtected(_) => format!(
                        "{target} is WithNav's own configuration or database and this command may change it; only your explicit request can change it"
                    ),
                    _ => format!(
                        "{target} is WithNav's own configuration; only your explicit request can change it"
                    ),
                },
                Vec::new(),
                trace,
            );
        }
    }

    // 5. The loop check: a loop is checked after the deny, the floor and the
    // protected check so that none is hidden by a question; bypass skips it.
    if input.repeats >= DOOM_LOOP_THRESHOLD {
        trace.doom_loop = true;
        let doom = match doom {
            Ok(rule) => rule,
            Err(error) => return unreadable(error),
        };
        match doom {
            Some(rule) if rule.effect == Effect::Deny => {
                trace.rule_id = Some(rule.id);
                trace.effect = Some(Effect::Deny);
                let message = format!(
                    "{} was called {} times in a row with the same arguments",
                    input.call.name, input.repeats
                );
                return Decision {
                    verdict: Verdict::Deny {
                        rule: Some(rule),
                        message,
                    },
                    trace,
                };
            }
            Some(rule) if rule.effect == Effect::Allow => {}
            _ if input.control == Control::Bypass && input.store.is_some() => {}
            _ => {
                return ask(
                    format!(
                        "{} was called {} times in a row with the same arguments",
                        input.call.name, input.repeats
                    ),
                    Vec::new(),
                    trace,
                );
            }
        }
    }

    // A guarded call runs unless a rule asks or it is dangerous. A skill is decided as
    // elsewhere, and so is everything when the rules cannot be opened.
    if let Control::Guarded { attended, .. } = input.control
        && input.store.is_some()
        && input.call.name != "skill"
    {
        if rules.result == RuleResult::Ask {
            let reason = "a permission rule asks for this call";
            trace.needs = Some(reason.into());
            return ask(reason.into(), Vec::new(), trace);
        }
        // A written allow covers the call, but a shell line, whose danger it cannot foresee.
        let written = rules.result == RuleResult::Allow && input.call.name != "bash";
        if written || guard.left.is_empty() {
            trace.rule_id = trace.rule_id.or(guard.allowed);
            trace.unconstrained = trace.rule_id.is_none();
            let by = match trace.rule_id {
                Some(_) => ApprovedBy::Rule,
                None => ApprovedBy::Unflagged,
            };
            return run(by, trace);
        }
        // For the danger alone, the decision model may approve; it never refuses by itself.
        let clear = floor == Floor::None;
        if attended && clear {
            let answer = flows
                .flow(&FlowQuery {
                    rule: RuleResult::NoRule,
                    matched: None,
                    floor: &floor,
                    protected_check: None,
                })
                .await;
            trace.flow_verdict = Some(answer.as_str());
            if answer == FlowAnswer::Allow {
                return run(ApprovedBy::Flow, trace);
            }
        }
        let names: Vec<&str> = guard
            .left
            .iter()
            .map(|rule| match rule.action.as_str() {
                "danger" => &rule.resource,
                _ => &rule.action,
            })
            .map(String::as_str)
            .collect();
        let reason = format!("this call is dangerous: {}", names.join(", "));
        trace.needs = Some(reason.clone());
        return ask(reason, if clear { guard.left } else { Vec::new() }, trace);
    }

    // 6. A free read inside the readable roots (`free_read`) runs with no rule and no
    // flow — today `lookup` reads no rule for it, so a written rule does not apply to it
    // yet — and a native write inside a temporary directory (`temp_write`) runs the
    // same way unless a written `ask` rule covers it. Both still went through the
    // loop check above, so a model re-reading the same file forever is stopped.
    if (free_read || temp_write) && rules.result != RuleResult::Ask {
        // A read inside the roots is never looked at by a rule at all
        // (`lookup` does not read them for it), so no rule, floor, bypass, flow
        // or Captain decided the call: it runs, and the table gets no row. A
        // temporary write does reach the rules (its path is also judged as an
        // `external_directory`), so it keeps its row.
        trace.unconstrained = free_read;
        return run(ApprovedBy::Rule, trace);
    }

    // 7. Bypass.
    if input.control == Control::Bypass && input.store.is_some() {
        return run(ApprovedBy::Bypass, trace);
    }

    // 8. An `allow` rule runs a call the Captain already approved without an
    // Instinct evaluation, by the Captain's decision of 2026-11-10 (ADR 0015).
    // `bash` is the exception: a rule on a shell prefix cannot foresee the line
    // that will run, so the flow keeps judging a destructive one. A rule-less
    // `allow` is a validated skill (`lookup`); it is a different provenance from
    // a written rule, hence the separate label. A list the Captain accepted is
    // consent of that second kind, `bash` included.
    let listed = input.control == Control::Listed && rules.result != RuleResult::Ask;
    if listed || (rules.result == RuleResult::Allow && input.call.name != "bash") {
        return run(
            if rules.rule.is_none() {
                ApprovedBy::Validation
            } else {
                ApprovedBy::Rule
            },
            trace,
        );
    }

    // 9. The permission flow, with the rules' result; when it does not decide, the Captain does.
    let answer = flows
        .flow(&FlowQuery {
            rule: rules.result,
            matched: rules.rule.as_ref(),
            floor: &floor,
            protected_check: trace.protected_check,
        })
        .await;
    trace.flow_verdict = Some(answer.as_str());
    let proposals = if input.store.is_none()
        || matches!(floor, Floor::Protected(_) | Floor::NamesProtected(_))
    {
        Vec::new()
    } else {
        rules.proposals
    };
    let reason = || match rules.result {
        RuleResult::Ask => "a permission rule asks for this call".to_owned(),
        _ => "no permission rule covers this call".to_owned(),
    };
    match answer {
        FlowAnswer::Allow => run(ApprovedBy::Flow, trace),
        FlowAnswer::Deny => Decision {
            verdict: Verdict::Deny {
                rule: None,
                message: "denied by the permission flow".into(),
            },
            trace,
        },
        FlowAnswer::AskCaptain => ask(
            "the permission flow wants your decision".into(),
            proposals,
            trace,
        ),
        // The Captain: Once, Always or Reject.
        FlowAnswer::ApplyRule if rules.result == RuleResult::Allow && rules.rule.is_none() => {
            run(ApprovedBy::Validation, trace)
        }
        FlowAnswer::ApplyRule if rules.result == RuleResult::Allow => run(ApprovedBy::Rule, trace),
        FlowAnswer::ApplyRule => ask(reason(), proposals, trace),
    }
}

fn project_roots(cx: &FloorContext) -> Vec<PathBuf> {
    cx.project_roots()
        .filter_map(|root| resolve_path(&root.to_string_lossy(), cx))
        .collect()
}

fn inside(path: &Path, roots: &[PathBuf]) -> bool {
    #[cfg(windows)]
    {
        roots
            .iter()
            .any(|root| crate::tools::win_path::path_within(path, root))
    }
    #[cfg(unix)]
    {
        roots.iter().any(|root| path.starts_with(root))
    }
}

fn path_argument(call: &ToolCall) -> Option<&str> {
    call.args.get("path").and_then(Value::as_str)
}

fn reads_inside_roots(input: &Input<'_>) -> bool {
    if !matches!(input.call.name.as_str(), "read" | "grep" | "glob") {
        return false;
    }
    let target = match (input.bound, path_argument(input.call)) {
        (Some(bound), _) => Some(bound.to_path_buf()),
        (None, Some(path)) => resolve_path(path, input.cx),
        // `grep` and `glob` default to the workspace.
        (None, None) => return input.call.name != "read",
    };
    let mut roots = project_roots(input.cx);
    roots.extend(
        input
            .cx
            .readable_roots
            .iter()
            .filter_map(|root| resolve_path(&root.to_string_lossy(), input.cx)),
    );
    target.is_some_and(|path| inside(&path, &roots))
}

/// Whether a native `write` or `edit` lands inside a temporary directory:
/// the system temp directory or a scratch directory, after every link is
/// followed, so a link in `/tmp` to a project file is not a temp write. A
/// project that itself lives in the temp directory is judged as a project.
fn writes_inside_temp(input: &Input<'_>) -> bool {
    if !matches!(input.call.name.as_str(), "write" | "edit") {
        return false;
    }
    let Some(target) = input
        .bound
        .map(Path::to_path_buf)
        .or_else(|| path_argument(input.call).and_then(|path| resolve_path(path, input.cx)))
    else {
        return false;
    };
    let roots: Vec<PathBuf> = input
        .cx
        .temp_roots
        .iter()
        .filter_map(|root| resolve_path(&root.to_string_lossy(), input.cx))
        .collect();
    // The workspace and its repository's worktrees are judged as the project.
    let worktrees: Vec<PathBuf> = std::iter::once(&input.cx.workspace)
        .chain(&input.cx.worktree_roots)
        .filter_map(|root| resolve_path(&root.to_string_lossy(), input.cx))
        .collect();
    inside(&target, &roots) && !worktrees.iter().any(|root| target.starts_with(root))
}

struct Item {
    result: RuleResult,
    rule: Option<Rule>,
    proposal: Option<RuleProposal>,
    label: String,
}

#[derive(Default)]
struct Evaluation {
    result: RuleResult,
    /// The rule behind `result`.
    rule: Option<Rule>,
    deny: Option<Rule>,
    /// "Always" proposals for the parts of the call no `allow` rule covers.
    proposals: Vec<RuleProposal>,
    matches: Value,
}

fn classify(rule: Option<Rule>, proposal: Option<RuleProposal>, label: String) -> Item {
    Item {
        result: match rule.as_ref().map(|rule| rule.effect) {
            None => RuleResult::NoRule,
            Some(Effect::Allow) => RuleResult::Allow,
            // A deny is split out by the caller.
            Some(Effect::Ask | Effect::Deny) => RuleResult::Ask,
        },
        rule,
        proposal,
        label,
    }
}

fn items(input: &Input<'_>) -> Result<Vec<Item>, Error> {
    let call = input.call;
    // A call a host's gate bound to its target is decided for its agent in its workspace: its
    // "Always" rules are saved for both, and those are the agent rules it matches beyond its own.
    let bound_agent = match input.bound {
        Some(_) => Some(crate::permission::rules::agent_in_workspace(
            input.agent,
            &input.cx.workspace,
        )?),
        None => None,
    };
    let bound_caller = match (input.bound, input.caller) {
        (Some(_), Some(caller)) => Some(crate::permission::rules::agent_in_workspace(
            caller,
            &input.cx.workspace,
        )?),
        _ => None,
    };
    // How much a rule holds a call back.
    let weight = |rule: &Option<Rule>| match rule.as_ref().map(|rule| rule.effect) {
        Some(Effect::Deny) => 2,
        Some(Effect::Ask) => 1,
        Some(Effect::Allow) | None => 0,
    };
    let find = |action: &str, resource: &str| {
        input
            .store
            .map_or(Ok(None), |store| -> Result<Option<Rule>, Error> {
                let workspace = &input.cx.workspace;
                let own = store.matching_bound(
                    action,
                    resource,
                    workspace,
                    input.agent,
                    bound_agent.as_ref(),
                )?;
                let Some(caller) = input.caller else {
                    return Ok(own);
                };
                // Never more than its caller: what refuses or asks it does the same to its helper.
                let its = store.matching_bound(
                    action,
                    resource,
                    workspace,
                    caller,
                    bound_caller.as_ref(),
                )?;
                Ok(if weight(&its) > weight(&own) {
                    its
                } else {
                    own
                })
            })
    };
    let project = |action: &str, resource: String| RuleProposal {
        action: action.to_owned(),
        resource,
        scope: match &bound_agent {
            Some(scope) => scope.clone(),
            None => RuleScope::Project(input.cx.workspace.clone()),
        },
    };
    let tool = call.name.as_str();
    match tool {
        "bash" => {
            let mut items = Vec::new();
            for command in input.commands {
                let Some(text) = command.rule_text.as_deref().filter(|_| !command.opaque) else {
                    // Syntax the splitter does not understand: no allow or ask
                    // rule matches, and "Always" is not offered.
                    let deny = opaque_deny(input)?;
                    let mut item = classify(None, None, command.raw.clone());
                    if let Some(rule) = deny {
                        item.result = RuleResult::Ask;
                        item.rule = Some(rule);
                    }
                    items.push(item);
                    continue;
                };
                let proposal = command
                    .save_pattern()
                    .map(|pattern| project("bash", pattern));
                items.push(classify(
                    find("bash", text)?,
                    proposal,
                    command.normalized.clone(),
                ));
            }
            if items.is_empty() {
                items.push(classify(None, None, String::new()));
            }
            Ok(items)
        }
        "read" | "grep" | "glob" | "write" | "edit" => {
            let resolved = match (input.bound, path_argument(call)) {
                (Some(bound), _) => bound.to_path_buf(),
                (None, None) => return Ok(vec![classify(find(tool, "*")?, None, "*".into())]),
                (None, Some(path)) => match resolve_path(path, input.cx) {
                    Some(resolved) => resolved,
                    None => return Ok(vec![classify(None, None, path.to_owned())]),
                },
            };
            let text = resolved.to_string_lossy().into_owned();
            let proposal = project(tool, literal(&text));
            let mut items = vec![classify(find(tool, &text)?, Some(proposal), text.clone())];
            if !inside(&resolved, &project_roots(input.cx)) {
                let parent = resolved.parent().map_or(String::new(), |p| {
                    #[cfg(windows)]
                    let separators: &[_] = &['/', '\\'];
                    #[cfg(unix)]
                    let separators: &[_] = &['/'];
                    p.to_string_lossy().trim_end_matches(separators).to_owned()
                });
                #[cfg(windows)]
                let separator = "\\";
                #[cfg(unix)]
                let separator = "/";
                let proposal = project(
                    "external_directory",
                    format!("{}*", literal(&format!("{parent}{separator}"))),
                );
                items.push(classify(
                    find("external_directory", &text)?,
                    Some(proposal),
                    format!("external_directory {text}"),
                ));
            }
            Ok(items)
        }
        "skill" => {
            let name = call.args.get("name").and_then(Value::as_str).unwrap_or("*");
            let resource = literal(name);
            let proposal = RuleProposal {
                action: "skill".into(),
                resource: resource.clone(),
                scope: RuleScope::Global,
            };
            Ok(vec![classify(
                find("skill", name)?,
                Some(proposal),
                name.to_owned(),
            )])
        }
        "fetch" => {
            let raw = call.args.get("url").and_then(Value::as_str).unwrap_or("*");
            // The rule lookup and the proposal use one representation, the one
            // the fetch tool would request. A URL the tool refuses gets no
            // proposal: "Always" must not save a rule for a call that cannot run.
            let (resource, proposal) = match fetch_url(raw) {
                Some(url) => (
                    canonical_url(&url),
                    Some(project(
                        "fetch",
                        crate::permission::rules::site_pattern(&url),
                    )),
                ),
                None => (raw.trim().to_owned(), None),
            };
            Ok(vec![classify(
                find("fetch", &resource)?,
                proposal,
                resource.clone(),
            )])
        }
        _ => {
            let proposal = RuleProposal {
                action: tool.to_owned(),
                resource: "*".into(),
                scope: RuleScope::Global,
            };
            Ok(vec![classify(find(tool, "*")?, Some(proposal), "*".into())])
        }
    }
}

/// The URL as the fetch tool validates it: http or https, a host, no
/// credentials.
fn fetch_url(raw: &str) -> Option<reqwest::Url> {
    let url = reqwest::Url::parse(raw.trim()).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some_and(|host| !host.is_empty())
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

/// Lowercase scheme and host, punycode host, default port dropped, `/` for an
/// empty path, no fragment (it is never sent).
fn canonical_url(url: &reqwest::Url) -> String {
    let mut url = url.clone();
    url.set_fragment(None);
    url.to_string()
}

fn evaluate(input: &Input<'_>) -> Result<Evaluation, Error> {
    let items = items(input)?;
    let matches = Value::Array(
        items
            .iter()
            .map(|item| {
                json!({
                    "command": item.label,
                    "rule_id": item.rule.as_ref().map(|rule| rule.id),
                    "effect": item.rule.as_ref().map(|rule| rule.effect),
                })
            })
            .collect(),
    );
    let deny = items
        .iter()
        .filter_map(|item| item.rule.as_ref())
        .find(|rule| rule.effect == Effect::Deny)
        .cloned();
    let strictest = |wanted| items.iter().find(|item| item.result == wanted);
    let (result, rule) = if let Some(item) = strictest(RuleResult::Ask) {
        (RuleResult::Ask, item.rule.clone())
    } else if strictest(RuleResult::NoRule).is_some() && input.validated && input.store.is_some() {
        (RuleResult::Allow, None)
    } else if strictest(RuleResult::NoRule).is_some() {
        (RuleResult::NoRule, None)
    } else {
        (
            RuleResult::Allow,
            items.first().and_then(|item| item.rule.clone()),
        )
    };
    // One opaque command makes a line impossible to save as a rule.
    let any_unsavable =
        items.iter().any(|item| item.proposal.is_none()) && input.call.name == "bash";
    let mut proposals: Vec<RuleProposal> = Vec::new();
    if !any_unsavable && items.iter().all(|item| item.rule.is_none()) {
        for item in &items {
            if item.result == RuleResult::NoRule
                && let Some(proposal) = &item.proposal
                && !proposals.contains(proposal)
            {
                proposals.push(proposal.clone());
            }
        }
    }
    Ok(Evaluation {
        result,
        rule,
        deny,
        proposals,
        matches,
    })
}

/// A `deny` rule whose resource is exactly `*` is the only rule an opaque
/// command can match, because it has no rule text to match anything narrower.
fn opaque_deny(input: &Input<'_>) -> Result<Option<Rule>, Error> {
    let Some(store) = input.store else {
        return Ok(None);
    };
    let workspace = crate::tools::canonical_path(&input.cx.workspace)?;
    Ok(store
        .list(&RuleFilter::default())?
        .into_iter()
        .filter(|rule| rule.effect == Effect::Deny && rule.resource == "*")
        .filter(|rule| pattern_matches(&rule.action, "bash"))
        .find(|rule| match &rule.scope {
            RuleScope::Global => true,
            RuleScope::Project(path) => {
                crate::tools::resolved_path_key(path) == crate::tools::resolved_path_key(&workspace)
            }
            RuleScope::Agent(name) => name == input.agent || input.caller == Some(name.as_str()),
            // Saved for file calls only, and never consulted for a shell command.
            RuleScope::AgentInWorkspace { .. } => false,
        }))
}

/// The permission pattern language: `*` matches any text, a backslash quotes a
/// star or another backslash.
fn pattern_matches(pattern: &str, text: &str) -> bool {
    let mut tokens: Vec<Option<char>> = Vec::new();
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' => tokens.push(None),
            '\\' if matches!(chars.peek(), Some('*' | '\\')) => tokens.push(chars.next()),
            _ => tokens.push(Some(c)),
        }
    }
    let text: Vec<char> = text.chars().collect();
    let (mut t, mut p, mut star, mut mark) = (0, 0, None, 0);
    while t < text.len() {
        match tokens.get(p) {
            Some(None) => {
                star = Some(p);
                mark = t;
                p += 1;
            }
            Some(Some(c)) if *c == text[t] => {
                p += 1;
                t += 1;
            }
            _ => match star {
                Some(s) => {
                    p = s + 1;
                    mark += 1;
                    t = mark;
                }
                None => return false,
            },
        }
    }
    tokens[p..].iter().all(Option::is_none)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permission::{rules::RuleOrigin, shell::split};

    struct Fixture {
        dir: tempfile::TempDir,
        store: PermissionStore,
        cx: FloorContext,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::tools::canonical_path(dir.path()).unwrap();
        for sub in [
            "project",
            "config/flows",
            "data",
            "home/.ssh",
            "outside",
            "tmp",
        ] {
            std::fs::create_dir_all(root.join(sub)).unwrap();
        }
        let store = PermissionStore::open(root.join("data")).unwrap();
        let cx = FloorContext {
            workspace: root.join("project"),
            writable_roots: Vec::new(),
            worktree_roots: Vec::new(),
            readable_roots: vec![root.join("skills")],
            temp_roots: vec![root.join("tmp")],
            config_dir: Some(root.join("config")),
            data_dir: Some(root.join("data")),
            home: Some(root.join("home")),
            ..FloorContext::default()
        };
        Fixture { dir, store, cx }
    }

    impl Fixture {
        fn root(&self) -> PathBuf {
            crate::tools::canonical_path(self.dir.path()).unwrap()
        }

        fn add(&self, action: &str, resource: &str, effect: Effect) -> Rule {
            self.store
                .add(
                    action,
                    resource,
                    effect,
                    RuleScope::Global,
                    RuleOrigin::Manual,
                )
                .unwrap()
        }

        fn decide_full(
            &self,
            control: Control,
            call: &ToolCall,
            repeats: usize,
            flows: &Script,
        ) -> Decision {
            let commands = match call.name.as_str() {
                "bash" => split(call.args["command"].as_str().unwrap()),
                _ => Vec::new(),
            };
            let input = Input {
                control,
                call,
                commands: &commands,
                cx: &self.cx,
                store: Some(&self.store),
                agent: "build",
                caller: None,
                repeats,
                validated: false,
                bound: None,
            };
            futures::executor::block_on(decide(&input, flows))
        }

        /// The flow answers `answer`; the protected check is unavailable.
        fn decide_with(
            &self,
            control: Control,
            call: &ToolCall,
            repeats: usize,
            answer: FlowAnswer,
        ) -> (Decision, usize) {
            let flows = Script::new(answer, ProtectedCheck::Unavailable);
            let decision = self.decide_full(control, call, repeats, &flows);
            (decision, flows.flow_calls.get())
        }

        fn decide(&self, control: Control, call: &ToolCall) -> Decision {
            self.decide_with(control, call, 1, FlowAnswer::ApplyRule).0
        }

        /// [`Self::decide_full`] for a call the Captain validated (a skill).
        fn decide_validated(&self, control: Control, call: &ToolCall, flows: &Script) -> Decision {
            let input = Input {
                control,
                call,
                commands: &[],
                cx: &self.cx,
                store: Some(&self.store),
                agent: "build",
                caller: None,
                repeats: 1,
                validated: true,
                bound: None,
            };
            futures::executor::block_on(decide(&input, flows))
        }
    }

    /// A scripted flow side that counts what it is asked.
    struct Script {
        answer: FlowAnswer,
        check: ProtectedCheck,
        flow_calls: std::cell::Cell<usize>,
        check_calls: std::cell::Cell<usize>,
        seen: std::cell::Cell<Option<(RuleResult, Option<i64>)>>,
    }

    // The scripted side is only used from one thread inside `block_on`.
    unsafe impl Sync for Script {}

    impl Script {
        fn new(answer: FlowAnswer, check: ProtectedCheck) -> Self {
            Self {
                answer,
                check,
                flow_calls: Default::default(),
                check_calls: Default::default(),
                seen: Default::default(),
            }
        }
    }

    impl PermissionFlows for Script {
        fn flow<'a>(&'a self, query: &'a FlowQuery<'a>) -> BoxFuture<'a, FlowAnswer> {
            self.seen
                .set(Some((query.rule, query.matched.map(|rule| rule.id))));
            self.flow_calls.set(self.flow_calls.get() + 1);
            Box::pin(async move { self.answer })
        }

        fn protected_check<'a>(&'a self, _: &'a FlowQuery<'a>) -> BoxFuture<'a, ProtectedCheck> {
            self.check_calls.set(self.check_calls.get() + 1);
            Box::pin(async move { self.check })
        }
    }

    fn call(name: &str, args: Value) -> ToolCall {
        ToolCall {
            id: "c".into(),
            name: name.into(),
            args,
            args_valid: true,
        }
    }

    fn bash(line: &str) -> ToolCall {
        call("bash", json!({"command": line}))
    }

    fn file(name: &str, path: &str) -> ToolCall {
        call(name, json!({"path": path}))
    }

    fn allow(verdict: FlowAnswer) -> FlowAnswer {
        verdict
    }

    fn run_by(decision: &Decision) -> Option<ApprovedBy> {
        match decision.verdict {
            Verdict::Run { approved_by } => Some(approved_by),
            _ => None,
        }
    }

    fn proposals(decision: &Decision) -> Vec<RuleProposal> {
        match &decision.verdict {
            Verdict::AskCaptain { always, .. } => always.clone(),
            other => panic!("not a question: {other:?}"),
        }
    }

    #[test]
    fn yolo_runs_everything_without_looking() {
        let f = fixture();
        f.add("*", "*", Effect::Deny);
        for call in [bash("rm -rf /"), file("write", ".env")] {
            let (decision, asked) = f.decide_with(Control::Yolo, &call, 9, allow(FlowAnswer::Deny));
            assert_eq!(run_by(&decision), Some(ApprovedBy::Yolo));
            assert_eq!(asked, 0);
        }
    }

    #[test]
    fn credential_asks_under_bypass_and_allow_rules_with_no_proposal() {
        let f = fixture();
        f.add("*", "*", Effect::Allow);
        for control in [Control::Normal, Control::Bypass] {
            for call in [
                file("read", ".env"),
                file("write", "~/.ssh/id_ed25519"),
                bash("cat .env"),
            ] {
                let (decision, asked) = f.decide_with(control, &call, 1, allow(FlowAnswer::Allow));
                assert!(
                    matches!(&decision.verdict, Verdict::AskCaptain { always, .. } if always.is_empty()),
                    "{call:?} {decision:?}"
                );
                assert_eq!(asked, 0);
                assert!(
                    decision
                        .trace
                        .floor
                        .as_deref()
                        .unwrap()
                        .starts_with("credential")
                );
            }
        }
    }

    #[test]
    fn protected_write_needs_a_passed_protected_check() {
        let f = fixture();
        let target = f.root().join("config/config.json").display().to_string();
        let write = file("write", &target);
        f.add("write", "*", Effect::Allow);
        // A generic flow allow, an allow rule and bypass do not satisfy it.
        for check in [ProtectedCheck::Failed, ProtectedCheck::Unavailable] {
            for control in [Control::Normal, Control::Bypass] {
                let flows = Script::new(FlowAnswer::Allow, check);
                let decision = f.decide_full(control, &write, 1, &flows);
                assert!(
                    matches!(&decision.verdict, Verdict::AskCaptain { always, .. } if always.is_empty()),
                    "{check:?} {decision:?}"
                );
                assert_eq!(flows.flow_calls.get(), 0);
                assert_eq!(flows.check_calls.get(), 1);
                assert_eq!(decision.trace.protected_check, Some(check));
            }
        }
        // Passed plus the flow's allow runs.
        let flows = Script::new(FlowAnswer::Allow, ProtectedCheck::Passed);
        let decision = f.decide_full(Control::Normal, &write, 1, &flows);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Flow));
        // Passed does not replace the flow: its question still applies and
        // never saves a rule for the protected file.
        let flows = Script::new(FlowAnswer::AskCaptain, ProtectedCheck::Passed);
        let decision = f.decide_full(Control::Normal, &write, 1, &flows);
        assert!(proposals(&decision).is_empty());
        // Under bypass only the protected check runs, never the flow.
        let flows = Script::new(FlowAnswer::Deny, ProtectedCheck::Passed);
        let decision = f.decide_full(Control::Bypass, &write, 1, &flows);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Bypass));
        assert_eq!((flows.check_calls.get(), flows.flow_calls.get()), (1, 0));
    }

    #[test]
    fn written_ask_has_no_always_proposal() {
        let f = fixture();
        f.add("bash", "*", Effect::Ask);
        let decision = f.decide(Control::Normal, &bash("git push origin feature"));
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
        assert!(proposals(&decision).is_empty(), "{decision:?}");
    }

    #[test]
    fn credential_deny_precedes_floor_question() {
        let f = fixture();
        f.add("read", "*", Effect::Deny);
        let target = f.root().join("home/.ssh/id_ed25519").display().to_string();
        for control in [Control::Normal, Control::Bypass] {
            let decision = f.decide(control, &file("read", &target));
            assert!(
                matches!(decision.verdict, Verdict::Deny { .. }),
                "{decision:?}"
            );
        }
    }

    #[test]
    fn protected_write_still_obeys_a_deny() {
        let f = fixture();
        let target = f.root().join("data/withnav.db").display().to_string();
        f.add("write", "*", Effect::Deny);
        let flows = Script::new(FlowAnswer::Allow, ProtectedCheck::Passed);
        let decision = f.decide_full(Control::Normal, &file("write", &target), 1, &flows);
        assert!(matches!(decision.verdict, Verdict::Deny { .. }));
        assert_eq!(flows.check_calls.get(), 0);
    }

    #[test]
    fn permission_writers_require_protected_check_under_bypass() {
        let f = fixture();
        for command in ["add", "revoke", "validate", "revoke-validation"] {
            let decision = f.decide(
                Control::Bypass,
                &bash(&format!("nav permissions {command} flow")),
            );
            assert!(
                matches!(decision.verdict, Verdict::AskCaptain { .. }),
                "{command}: {decision:?}"
            );
            assert!(proposals(&decision).is_empty());
        }
        for command in ["list", "history", "validations"] {
            let decision = f.decide(
                Control::Bypass,
                &bash(&format!("nav permissions {command}")),
            );
            assert_eq!(run_by(&decision), Some(ApprovedBy::Bypass), "{command}");
        }
    }

    #[test]
    fn a_command_naming_the_database_goes_through_the_protected_check() {
        let f = fixture();
        let db = f.root().join("data/withnav.db").display().to_string();
        for line in [
            format!("sqlite3 -readonly {db} 'SELECT 1'"),
            format!("sqlite3 {db} 'DELETE FROM permission_rules'"),
        ] {
            let flows = Script::new(FlowAnswer::Allow, ProtectedCheck::Passed);
            let decision = f.decide_full(Control::Normal, &bash(&line), 1, &flows);
            assert_eq!(run_by(&decision), Some(ApprovedBy::Flow), "{line}");
            assert_eq!(flows.check_calls.get(), 1);
            let flows = Script::new(FlowAnswer::Allow, ProtectedCheck::Failed);
            let decision = f.decide_full(Control::Bypass, &bash(&line), 1, &flows);
            assert!(
                matches!(decision.verdict, Verdict::AskCaptain { .. }),
                "{line}"
            );
            assert!(proposals(&decision).is_empty());
        }
    }

    #[test]
    fn bash_touching_protected_state_asks() {
        let f = fixture();
        f.add("bash", "nav permissions *", Effect::Allow);
        let decision = f.decide(Control::Normal, &bash("nav permissions add bash '*' allow"));
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
        assert!(proposals(&decision).is_empty());
    }

    #[test]
    fn reads_inside_roots_run_without_rule_or_flow() {
        let f = fixture();
        let skill = f.root().join("skills/a/SKILL.md").display().to_string();
        f.add("read", "*", Effect::Ask);
        for call in [
            file("read", "src/a.rs"),
            file("grep", "."),
            call("glob", json!({"pattern": "*.rs"})),
            file("read", &skill),
        ] {
            let (decision, asked) =
                f.decide_with(Control::Normal, &call, 1, allow(FlowAnswer::Deny));
            assert_eq!(run_by(&decision), Some(ApprovedBy::Rule), "{call:?}");
            assert_eq!(asked, 0);
            // Nothing decided it: no rule was read, no flow asked.
            assert!(decision.trace.unconstrained, "{call:?}");
        }
        // Outside the roots a read goes through the rules.
        let outside = f.root().join("outside/x").display().to_string();
        let decision = f.decide(Control::Normal, &file("read", &outside));
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
        assert!(!decision.trace.unconstrained);
    }

    /// A temporary write still goes through the rule lookup (its path is also
    /// judged as an `external_directory`), so it is not the undecided case and
    /// keeps its row.
    #[test]
    fn a_temporary_write_is_a_decision() {
        let mut f = fixture();
        f.cx.temp_roots = vec![f.root()];
        let target = f.root().join("tmp/x");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let call = file("write", &target.display().to_string());
        let (decision, asked) = f.decide_with(Control::Normal, &call, 1, FlowAnswer::Deny);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Rule));
        assert_eq!(asked, 0);
        assert!(!decision.trace.unconstrained);
    }

    /// Every other way a call runs is a decision and keeps its row.
    #[test]
    fn a_decided_call_is_never_unconstrained() {
        let f = fixture();
        f.add("bash", "echo *", Effect::Allow);
        for (control, answer, call) in [
            (Control::Normal, FlowAnswer::Allow, bash("git status")),
            (Control::Bypass, FlowAnswer::ApplyRule, bash("git status")),
            (Control::Normal, FlowAnswer::ApplyRule, bash("echo hi")),
        ] {
            let (decision, _) = f.decide_with(control, &call, 1, answer);
            assert!(
                matches!(decision.verdict, Verdict::Run { .. }),
                "{control:?}"
            );
            assert!(!decision.trace.unconstrained, "{control:?} {answer:?}");
        }
        // Yolo is never marked: the caller drops its row by control level, so a
        // flag here would be a second, divergent source of truth.
        let decision = f.decide(Control::Yolo, &bash("echo hi"));
        assert_eq!(run_by(&decision), Some(ApprovedBy::Yolo));
        assert!(!decision.trace.unconstrained);
    }

    /// A fixture whose repository has a second worktree `wt`, next to the project.
    fn with_worktree() -> (Fixture, PathBuf) {
        let mut f = fixture();
        let wt = f.root().join("wt");
        std::fs::create_dir_all(wt.join("src")).unwrap();
        f.cx.worktree_roots = vec![wt.clone()];
        (f, wt)
    }

    fn in_wt(wt: &Path, name: &str) -> String {
        wt.join(name).display().to_string()
    }

    #[test]
    fn a_worktree_of_the_repository_is_judged_as_the_workspace() {
        let (f, wt) = with_worktree();
        f.add("read", "*", Effect::Ask);
        f.add("write", "*", Effect::Allow);
        f.add("edit", "*", Effect::Allow);
        for call in [
            file("read", &in_wt(&wt, "src/a.rs")),
            file("grep", &in_wt(&wt, "src")),
            file("glob", &in_wt(&wt, "src")),
            file("write", &in_wt(&wt, "src/new.rs")),
            file("edit", &in_wt(&wt, "src/a.rs")),
        ] {
            // A read inside the roots is free, and the `allow` rule covers the
            // write and the edit: none of them asks the flow, whose contradicting
            // answer would otherwise deny the call.
            let (decision, asked) = f.decide_with(Control::Normal, &call, 1, FlowAnswer::Deny);
            let relative = Path::new(call.args["path"].as_str().unwrap())
                .strip_prefix(&wt)
                .unwrap()
                .display()
                .to_string();
            let relative = file(&call.name, &relative);
            let (same, _) = f.decide_with(Control::Normal, &relative, 1, FlowAnswer::Deny);
            assert_eq!(run_by(&decision), Some(ApprovedBy::Rule), "{call:?}");
            assert_eq!(decision.verdict, same.verdict, "{call:?}");
            assert_eq!(decision.trace.rule_id, same.trace.rule_id, "{call:?}");
            assert_eq!(decision.trace.effect, same.trace.effect, "{call:?}");
            assert_eq!(asked, 0, "{call:?}");
        }
    }

    #[test]
    fn another_repository_and_plain_folders_still_ask() {
        let (f, _) = with_worktree();
        f.add("read", "*", Effect::Allow);
        f.add("write", "*", Effect::Allow);
        for call in [
            file("read", &f.root().join("outside/x").display().to_string()),
            file(
                "write",
                &f.root().join("other-repo/x").display().to_string(),
            ),
            // A sibling that only shares the worktree's name prefix is another folder.
            file("write", &f.root().join("wt-other/x").display().to_string()),
        ] {
            let decision = f.decide(Control::Normal, &call);
            assert!(
                matches!(decision.verdict, Verdict::AskCaptain { .. }),
                "{call:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_a_worktree_does_not_inherit_the_exception() {
        let (f, wt) = with_worktree();
        f.add("read", "*", Effect::Allow);
        f.add("write", "*", Effect::Allow);
        let outside = f.root().join("outside");
        std::os::unix::fs::symlink(&outside, wt.join("out")).unwrap();
        std::os::unix::fs::symlink(f.root().join("home/.ssh"), wt.join("ssh")).unwrap();
        for call in [
            file("write", &in_wt(&wt, "out/x")),
            file("read", &in_wt(&wt, "out/x")),
            file("write", &in_wt(&wt, "ssh/key")),
        ] {
            let decision = f.decide(Control::Normal, &call);
            assert!(
                matches!(decision.verdict, Verdict::AskCaptain { .. }),
                "{call:?}"
            );
        }
    }

    #[test]
    fn the_floor_applies_inside_a_worktree() {
        let (mut f, wt) = with_worktree();
        f.add("write", "*", Effect::Allow);
        f.add("read", "*", Effect::Allow);
        // The configuration, the database and a credential file asked in the workspace; they ask here.
        std::fs::create_dir_all(wt.join("config")).unwrap();
        f.cx.config_dir = Some(wt.join("config"));
        f.cx.data_dir = Some(wt.join("data"));
        for path in [
            "config/config.json",
            "data/withnav.db",
            ".env",
            ".ssh/id_rsa",
        ] {
            let call = file("write", &in_wt(&wt, path));
            let decision = f.decide(Control::Normal, &call);
            assert!(
                matches!(decision.verdict, Verdict::AskCaptain { .. }),
                "{path}"
            );
            assert!(decision.trace.floor.is_some(), "{path}");
        }
    }

    #[test]
    fn a_written_rule_still_wins_inside_a_worktree() {
        let (f, wt) = with_worktree();
        f.add("write", "*", Effect::Allow);
        let denied = in_wt(&wt, "src/denied.rs");
        f.add("write", &literal(&denied), Effect::Deny);
        let decision = f.decide(Control::Normal, &file("write", &denied));
        assert!(matches!(decision.verdict, Verdict::Deny { .. }));
        let asked = in_wt(&wt, "src/asked.rs");
        f.add("write", &literal(&asked), Effect::Ask);
        let decision = f.decide(Control::Normal, &file("write", &asked));
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
        let free = in_wt(&wt, "src/free.rs");
        let decision = f.decide(Control::Normal, &file("write", &free));
        assert_eq!(run_by(&decision), Some(ApprovedBy::Rule));
    }

    #[test]
    fn a_worktree_under_temp_is_not_a_temp_write() {
        let (mut f, wt) = with_worktree();
        f.cx.temp_roots = vec![f.root()];
        f.cx.workspace = f.root().join("project");
        // Judged as the workspace, not short-circuited as scratch space: with no
        // rule the flow is consulted and its question decides the call.
        let (decision, asked) = f.decide_with(
            Control::Normal,
            &file("write", &in_wt(&wt, "src/a.rs")),
            1,
            FlowAnswer::AskCaptain,
        );
        assert_eq!(asked, 1);
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
    }

    #[cfg(windows)]
    #[test]
    fn windows_project_aliases_are_inside_and_free_to_read() {
        let f = fixture();
        let target = f.cx.workspace.join("file.txt");
        std::fs::write(&target, "content").unwrap();
        let mut spellings = vec![
            target.display().to_string().to_uppercase(),
            format!("{}.", target.display()),
            f.cx.workspace.join("file.txt ").display().to_string(),
        ];
        if let Some(alias) = crate::tools::win_path::short_alias(&f.cx.workspace) {
            spellings.push(alias.join("file.txt").display().to_string());
        }
        for path in spellings {
            let resolved = resolve_path(&path, &f.cx).unwrap();
            assert!(inside(&resolved, &project_roots(&f.cx)), "{path}");
            let (decision, asked) = f.decide_with(
                Control::Normal,
                &file("read", &path),
                1,
                allow(FlowAnswer::Deny),
            );
            assert_eq!(run_by(&decision), Some(ApprovedBy::Rule), "{path}");
            assert_eq!(asked, 0);
        }
    }

    #[test]
    fn writes_inside_a_temp_directory_run_without_the_flow() {
        let f = fixture();
        let temp = |name: &str| f.root().join("tmp").join(name).display().to_string();
        for call in [
            file("write", &temp("x")),
            file("edit", &temp("deep/new/y.txt")),
        ] {
            let (decision, asked) =
                f.decide_with(Control::Normal, &call, 1, allow(FlowAnswer::Deny));
            assert_eq!(run_by(&decision), Some(ApprovedBy::Rule), "{call:?}");
            assert_eq!(asked, 0);
        }
        // The real system temp directory too.
        let cx = FloorContext {
            temp_roots: floor::system_temp_roots(),
            ..f.cx.clone()
        };
        let fixture = Fixture { cx, ..f };
        let (decision, asked) = fixture.decide_with(
            Control::Normal,
            &file(
                "write",
                &std::env::temp_dir()
                    .join("withnav-temp-write-test/x")
                    .display()
                    .to_string(),
            ),
            1,
            FlowAnswer::Deny,
        );
        assert_eq!(run_by(&decision), Some(ApprovedBy::Rule));
        assert_eq!(asked, 0);
    }

    #[test]
    fn a_temp_write_still_meets_rules_the_floor_and_links() {
        let f = fixture();
        let target = f.root().join("tmp/x").display().to_string();
        // A written deny on the path denies.
        f.add("write", &literal(&target), Effect::Deny);
        let decision = f.decide(Control::Normal, &file("write", &target));
        assert!(matches!(decision.verdict, Verdict::Deny { .. }));
        // A credential-looking path asks.
        let key = f.root().join("tmp/.env").display().to_string();
        let (decision, asked) =
            f.decide_with(Control::Normal, &file("write", &key), 1, FlowAnswer::Allow);
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
        assert_eq!(asked, 0);
        // A link in the temp directory to a project file is a project write.
        // Creating a symlink needs a privilege on Windows: Unix only.
        #[cfg(unix)]
        {
            let link = f.root().join("tmp/link");
            std::os::unix::fs::symlink(f.cx.workspace.join("a.rs"), &link).unwrap();
            let (decision, asked) = f.decide_with(
                Control::Normal,
                &file("write", &link.display().to_string()),
                1,
                FlowAnswer::AskCaptain,
            );
            assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
            assert_eq!(asked, 1);
        }
        // An ask rule still asks.
        let other = f.root().join("tmp/y").display().to_string();
        f.add("write", &literal(&other), Effect::Ask);
        let decision = f.decide(Control::Normal, &file("write", &other));
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
    }

    #[test]
    fn an_edit_outside_temp_still_goes_to_the_flow() {
        let f = fixture();
        for path in [
            "src/a.rs".to_owned(),
            f.root().join("outside/b").display().to_string(),
        ] {
            let (decision, asked) = f.decide_with(
                Control::Normal,
                &file("edit", &path),
                1,
                FlowAnswer::AskCaptain,
            );
            assert!(
                matches!(decision.verdict, Verdict::AskCaptain { .. }),
                "{path}"
            );
            assert_eq!(asked, 1, "{path}");
        }
        // A project that lives in the temp directory is judged as a project.
        let cx = FloorContext {
            temp_roots: vec![f.root()],
            ..f.cx.clone()
        };
        let inner = Fixture { cx, ..f };
        let (_, asked) = inner.decide_with(
            Control::Normal,
            &file("write", "src/a.rs"),
            1,
            FlowAnswer::AskCaptain,
        );
        assert_eq!(asked, 1);
        let f = inner;
        // A bash write to the temp directory is the flow's to judge.
        let line = format!("echo x > {}", f.root().join("tmp/x").display());
        let (_, asked) = f.decide_with(Control::Normal, &bash(&line), 1, FlowAnswer::Allow);
        assert_eq!(asked, 1);
    }

    /// The calls an `allow` rule covers without a flow: reads, searches, writes
    /// and edits the rule matches outside the free roots, and a fetch. Reads
    /// inside the readable roots and eligible temp writes already return before
    /// this exit, so they would not exercise it.
    #[test]
    fn an_allow_rule_runs_a_native_call_without_the_flow() {
        let f = fixture();
        for action in ["read", "grep", "glob", "write", "edit"] {
            f.add(action, "*", Effect::Allow);
        }
        f.add("external_directory", "*", Effect::Allow);
        f.add("fetch", "https://docs.rs/*", Effect::Allow);
        let project = |name: &str| f.cx.workspace.join(name).display().to_string();
        let outside = f.root().join("outside").display().to_string();
        for call in [
            file("read", &format!("{outside}/x")),
            file("grep", &outside),
            call("glob", json!({"pattern": "*.rs", "path": outside})),
            file("write", &project("new.rs")),
            file("edit", &project("a.rs")),
            fetch("https://docs.rs/x"),
        ] {
            // The contradicting answer proves the flow was never consulted: a
            // `deny` would refuse the call, an `ask` would raise a question.
            let (decision, asked) = f.decide_with(Control::Normal, &call, 1, FlowAnswer::Deny);
            assert_eq!(run_by(&decision), Some(ApprovedBy::Rule), "{call:?}");
            assert_eq!(asked, 0, "{call:?}: the flow was consulted");
            assert_eq!(decision.trace.flow_verdict, None, "{call:?}");
            assert!(decision.trace.rule_id.is_some(), "{call:?}");
        }
    }

    #[test]
    fn an_allow_rule_on_bash_still_reaches_the_flow() {
        let f = fixture();
        f.add("bash", "git status *", Effect::Allow);
        // The rule is a prefix: the line it runs is still the flow's to judge.
        let (decision, asked) =
            f.decide_with(Control::Normal, &bash("git status"), 1, FlowAnswer::Deny);
        assert_eq!(asked, 1);
        assert!(
            matches!(decision.verdict, Verdict::Deny { .. }),
            "{decision:?}"
        );
        let (decision, asked) =
            f.decide_with(Control::Normal, &bash("git status"), 1, FlowAnswer::Allow);
        assert_eq!(asked, 1);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Flow));
        // A flow that says nothing still leaves the rule in force.
        let (decision, asked) = f.decide_with(
            Control::Normal,
            &bash("git status"),
            1,
            FlowAnswer::ApplyRule,
        );
        assert_eq!(asked, 1);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Rule));
    }

    #[test]
    fn an_allowed_native_call_still_obeys_the_rules_above_the_flow() {
        let f = fixture();
        f.add("write", "*", Effect::Allow);
        let write = file("write", &f.cx.workspace.join("a.rs").display().to_string());
        // Three identical calls in a turn ask before the allow-rule early return.
        let (decision, asked) = f.decide_with(
            Control::Normal,
            &write,
            DOOM_LOOP_THRESHOLD,
            FlowAnswer::Allow,
        );
        assert!(
            matches!(decision.verdict, Verdict::AskCaptain { .. }),
            "{decision:?}"
        );
        assert_eq!(asked, 0);
        // Bypass keeps its own provenance.
        let (decision, _) = f.decide_with(Control::Bypass, &write, 1, FlowAnswer::Deny);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Bypass));
        // A deny on the path is final.
        let denied = f.cx.workspace.join("b.rs").display().to_string();
        f.add("write", &literal(&denied), Effect::Deny);
        let (decision, _) = f.decide_with(
            Control::Normal,
            &file("write", &denied),
            1,
            FlowAnswer::Allow,
        );
        assert!(matches!(decision.verdict, Verdict::Deny { .. }));
    }

    #[test]
    fn a_validated_call_with_no_rule_runs_without_the_flow() {
        let f = fixture();
        let skill = call("skill", json!({"name": "release"}));
        // The Captain validated the content and no rule covers it: the flow is
        // not asked, and the provenance is the validation, not a rule.
        let flows = Script::new(FlowAnswer::Deny, ProtectedCheck::Unavailable);
        let decision = f.decide_validated(Control::Normal, &skill, &flows);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Validation));
        assert_eq!((flows.flow_calls.get(), decision.trace.rule_id), (0, None));
        // An explicit `allow` rule is a written rule, not the validation.
        let allow = f.add("skill", "release", Effect::Allow);
        let flows = Script::new(FlowAnswer::Deny, ProtectedCheck::Unavailable);
        let decision = f.decide_validated(Control::Normal, &skill, &flows);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Rule));
        assert_eq!(
            (decision.trace.rule_id, flows.flow_calls.get()),
            (Some(allow.id), 0)
        );
        f.store.revoke(allow.id).unwrap();
        // An `ask` rule still asks; the validation does not resolve it.
        let ask = f.add("skill", "release", Effect::Ask);
        let flows = Script::new(FlowAnswer::ApplyRule, ProtectedCheck::Unavailable);
        let decision = f.decide_validated(Control::Normal, &skill, &flows);
        assert!(
            matches!(decision.verdict, Verdict::AskCaptain { .. }),
            "{decision:?}"
        );
        assert_eq!(flows.flow_calls.get(), 1);
        // A `deny` rule is final and never reaches a flow.
        f.store.revoke(ask.id).unwrap();
        let deny = f.add("skill", "release", Effect::Deny);
        let flows = Script::new(FlowAnswer::Allow, ProtectedCheck::Unavailable);
        let decision = f.decide_validated(Control::Normal, &skill, &flows);
        assert!(
            matches!(&decision.verdict, Verdict::Deny { rule: Some(rule), .. } if rule.id == deny.id)
        );
        assert_eq!(flows.flow_calls.get(), 0);
    }

    #[test]
    fn an_allow_rule_never_stands_in_for_the_protected_check() {
        let f = fixture();
        let target = f.root().join("config/config.json").display().to_string();
        f.add("write", "*", Effect::Allow);
        f.add("external_directory", "*", Effect::Allow);
        let write = file("write", &target);
        for check in [ProtectedCheck::Failed, ProtectedCheck::Unavailable] {
            let flows = Script::new(FlowAnswer::Allow, check);
            let decision = f.decide_full(Control::Normal, &write, 1, &flows);
            assert!(
                matches!(&decision.verdict, Verdict::AskCaptain { always, .. } if always.is_empty()),
                "{check:?} {decision:?}"
            );
            assert_eq!((flows.flow_calls.get(), flows.check_calls.get()), (0, 1));
        }
        // A passed check does not turn the rule into a flow allow either: the
        // call runs under the rule, and the flow is never asked.
        let flows = Script::new(FlowAnswer::Deny, ProtectedCheck::Passed);
        let decision = f.decide_full(Control::Normal, &write, 1, &flows);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Rule));
        assert_eq!((flows.flow_calls.get(), flows.check_calls.get()), (0, 1));
    }

    #[test]
    fn deny_comes_before_bypass_and_flow() {
        let f = fixture();
        let rule = f.add("bash", "rm *", Effect::Deny);
        for control in [Control::Normal, Control::Bypass] {
            let (decision, asked) =
                f.decide_with(control, &bash("rm -rf build"), 1, allow(FlowAnswer::Allow));
            assert!(
                matches!(&decision.verdict, Verdict::Deny { rule: Some(r), .. } if r.id == rule.id)
            );
            assert_eq!(asked, 0);
            assert_eq!(decision.trace.rule_id, Some(rule.id));
        }
    }

    #[test]
    fn bash_is_judged_per_command_and_the_strictest_wins() {
        let f = fixture();
        f.add("bash", "git status *", Effect::Allow);
        f.add("bash", "cargo test *", Effect::Allow);
        let (decision, asked) = f.decide_with(
            Control::Normal,
            &bash("git status && cargo test -p a"),
            1,
            FlowAnswer::ApplyRule,
        );
        assert_eq!(run_by(&decision), Some(ApprovedBy::Rule));
        assert_eq!(asked, 1);
        // A partially matched line asks without proposing reusable approval.
        let decision = f.decide(Control::Normal, &bash("git status && rm -rf x"));
        let always = proposals(&decision);
        assert!(always.is_empty());
        // One denied command denies the line.
        f.add("bash", "rm *", Effect::Deny);
        let decision = f.decide(Control::Bypass, &bash("git status && rm -rf x"));
        assert!(matches!(decision.verdict, Verdict::Deny { .. }));
        // An ask rule on one command makes the line ask even when the flow is silent.
        f.add("bash", "git push *", Effect::Ask);
        let decision = f.decide(Control::Normal, &bash("git status && git push origin main"));
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
    }

    #[test]
    fn bash_rules_match_rule_text_and_not_the_display_text() {
        let f = fixture();
        f.add("bash", "git push *", Effect::Deny);
        let decision = f.decide(Control::Bypass, &bash("git -C ../x push origin main"));
        assert!(matches!(decision.verdict, Verdict::Deny { .. }));
        f.add("bash", "git status *", Effect::Allow);
        let decision = f.decide(Control::Normal, &bash("git status"));
        assert_eq!(run_by(&decision), Some(ApprovedBy::Rule));
    }

    #[test]
    fn opaque_commands_only_meet_a_deny_on_star() {
        let f = fixture();
        let line = "if true; then ls; fi";
        assert!(split(line)[0].opaque);
        f.add("bash", "*", Effect::Allow);
        f.add("bash", "if *", Effect::Allow);
        f.add("bash", "if *", Effect::Deny);
        let (decision, asked) =
            f.decide_with(Control::Normal, &bash(line), 1, FlowAnswer::ApplyRule);
        assert!(proposals(&decision).is_empty());
        assert_eq!(asked, 1);
        // Even with a flow allow, "Always" is not offered for the question the flow raises.
        let (decision, _) = f.decide_with(
            Control::Normal,
            &bash(line),
            1,
            allow(FlowAnswer::AskCaptain),
        );
        assert!(proposals(&decision).is_empty());
        let (decision, _) = f.decide_with(Control::Bypass, &bash(line), 1, FlowAnswer::ApplyRule);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Bypass));
        let star = f.add("bash", "*", Effect::Deny);
        let decision = f.decide(Control::Bypass, &bash(line));
        assert!(
            matches!(&decision.verdict, Verdict::Deny { rule: Some(r), .. } if r.id == star.id)
        );
    }

    #[test]
    fn destructive_or_writing_commands_offer_no_always() {
        let f = fixture();
        for line in [
            "rm -v f",
            "echo x > f",
            "git status && rm -v f",
            "sqlite3 x.db .tables",
        ] {
            let decision = f.decide(Control::Normal, &bash(line));
            assert!(proposals(&decision).is_empty(), "{line}");
        }
        for (line, pattern) in [
            ("sqlite3 -readonly x.db 'SELECT 1'", "sqlite3 *"),
            ("git status", "git status *"),
        ] {
            let always = proposals(&f.decide(Control::Normal, &bash(line)));
            assert_eq!(always.len(), 1, "{line}");
            assert_eq!(always[0].resource, pattern);
        }
    }

    #[test]
    fn a_line_with_an_opaque_part_offers_no_always() {
        let f = fixture();
        let decision = f.decide(
            Control::Normal,
            &bash("git status && for i in 1; do ls; done"),
        );
        assert!(proposals(&decision).is_empty());
    }

    #[test]
    fn outside_project_write_asks_and_needs_both_rules() {
        let f = fixture();
        let target = resolve_path(
            &f.root().join("outside/note.txt").display().to_string(),
            &f.cx,
        )
        .unwrap()
        .display()
        .to_string();
        let write = file("write", &target);
        let decision = f.decide(Control::Normal, &write);
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
        let always = proposals(&decision);
        assert_eq!(always.len(), 2);
        assert_eq!(always[0].action, "write");
        assert_eq!(always[0].resource, literal(&target));
        assert_eq!(always[1].action, "external_directory");
        assert_eq!(
            always[1].resource,
            format!(
                "{}*",
                literal(&format!(
                    "{}{}",
                    f.root().join("outside").display(),
                    std::path::MAIN_SEPARATOR
                ))
            )
        );
        // The file rule alone is not enough.
        f.add("write", &literal(&target), Effect::Allow);
        let decision = f.decide(Control::Normal, &write);
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
        assert!(proposals(&decision).is_empty());
        // Both together allow it.
        f.add(
            "external_directory",
            &format!(
                "{}*",
                literal(&format!(
                    "{}{}",
                    f.root().join("outside").display(),
                    std::path::MAIN_SEPARATOR
                ))
            ),
            Effect::Allow,
        );
        let decision = f.decide(Control::Normal, &write);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Rule));
        // A deny on the directory wins over the allowed file.
        f.add(
            "external_directory",
            &format!(
                "{}*",
                literal(&format!(
                    "{}{}",
                    f.root().join("outside").display(),
                    std::path::MAIN_SEPARATOR
                ))
            ),
            Effect::Deny,
        );
        let decision = f.decide(Control::Normal, &write);
        assert!(matches!(decision.verdict, Verdict::Deny { .. }));
    }

    #[cfg(unix)]
    #[test]
    fn external_directory_proposal_preserves_a_trailing_backslash() {
        let f = fixture();
        let directory = f.root().join("outside\\");
        std::fs::create_dir(&directory).unwrap();
        let target = directory.join("note.txt");
        let decision = f.decide(Control::Normal, &file("write", &target.to_string_lossy()));
        let always = proposals(&decision);
        assert_eq!(always[1].action, "external_directory");
        assert_eq!(
            always[1].resource,
            format!("{}*", literal(&format!("{}/", directory.display())))
        );
        f.add("write", &literal(&target.to_string_lossy()), Effect::Allow);
        f.add("external_directory", &always[1].resource, Effect::Allow);
        assert_eq!(
            run_by(&f.decide(Control::Normal, &file("write", &target.to_string_lossy()))),
            Some(ApprovedBy::Rule)
        );
    }

    #[test]
    fn inside_project_file_rules_use_the_canonical_literal_path() {
        let f = fixture();
        #[cfg(unix)]
        let filename = "a*b.txt";
        #[cfg(windows)]
        let filename = "a[b].txt";
        let target = f.cx.workspace.join(filename);
        let resource = literal(&target.display().to_string());
        f.add("write", &resource, Effect::Allow);
        let decision = f.decide(Control::Normal, &file("write", filename));
        assert_eq!(run_by(&decision), Some(ApprovedBy::Rule), "{decision:?}");
        // A star in the name is not a wildcard.
        let decision = f.decide(Control::Normal, &file("write", "aXb.txt"));
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
        let always = proposals(&decision);
        assert_eq!(always.len(), 1);
        assert_eq!(always[0].scope, RuleScope::Project(f.cx.workspace.clone()));
        assert_eq!(
            always[0].resource,
            literal(&f.cx.workspace.join("aXb.txt").display().to_string())
        );
        // A relative path and `..` fold to the same resource.
        let decision = f.decide(
            Control::Normal,
            &file("write", &format!("src/../{filename}")),
        );
        assert_eq!(run_by(&decision), Some(ApprovedBy::Rule));
    }

    fn fetch(url: &str) -> ToolCall {
        call("fetch", json!({ "url": url }))
    }

    #[test]
    fn fetch_uses_the_url_and_proposes_the_origin() {
        let f = fixture();
        let decision = f.decide(Control::Normal, &fetch("https://docs.rs/x/y?q=1"));
        let always = proposals(&decision);
        assert_eq!(always.len(), 1);
        assert_eq!(always[0].action, "fetch");
        assert_eq!(always[0].resource, "https://docs.rs/*");
        assert_eq!(always[0].scope, RuleScope::Project(f.cx.workspace.clone()));
        f.add("fetch", "https://docs.rs/*", Effect::Allow);
        let decision = f.decide(Control::Normal, &fetch("https://docs.rs/x"));
        assert_eq!(run_by(&decision), Some(ApprovedBy::Rule));
        let decision = f.decide(Control::Normal, &fetch("https://evil.example/x"));
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
    }

    #[test]
    fn fetch_urls_have_one_canonical_form_for_lookup_and_proposal() {
        let f = fixture();
        // Whatever the spelling, "Always" saves a rule the same call then matches.
        for (url, origin) in [
            ("https://docs.rs", "https://docs.rs"),
            ("HTTPS://Docs.RS/A?b#frag", "https://docs.rs"),
            ("https://docs.rs:443/x", "https://docs.rs"),
            ("http://docs.rs:80/x", "http://docs.rs"),
            ("https://docs.rs:8443/x", "https://docs.rs:8443"),
            ("http://localhost:3000/", "http://localhost:3000"),
            ("https://bücher.example/x", "https://xn--bcher-kva.example"),
            ("http://[::1]:8080/x", "http://[::1]:8080"),
            ("https://[2001:DB8::1]/", "https://[2001:db8::1]"),
            ("  https://docs.rs/x  ", "https://docs.rs"),
        ] {
            let always = proposals(&f.decide(Control::Normal, &fetch(url)));
            assert_eq!(always.len(), 1, "{url}");
            assert_eq!(always[0].resource, format!("{origin}/*"), "{url}");
            let rule = f.add("fetch", &always[0].resource, Effect::Allow);
            let decision = f.decide(Control::Normal, &fetch(url));
            assert_eq!(run_by(&decision), Some(ApprovedBy::Rule), "{url}");
            f.store.revoke(rule.id).unwrap();
        }
        // A rule on the exact canonical URL matches the other spellings of it.
        f.add("fetch", "https://docs.rs/a", Effect::Deny);
        for url in ["HTTPS://DOCS.rs:443/a", "https://docs.rs/a#top"] {
            let decision = f.decide(Control::Bypass, &fetch(url));
            assert!(matches!(decision.verdict, Verdict::Deny { .. }), "{url}");
        }
    }

    #[test]
    fn fetch_urls_the_tool_refuses_get_no_proposal() {
        let f = fixture();
        for url in [
            "https://user@docs.rs/x",
            "https://user:pw@docs.rs/x",
            "ftp://docs.rs/x",
            "file:///etc/passwd",
            "not a url",
            "https://",
        ] {
            let decision = f.decide(Control::Normal, &fetch(url));
            assert!(proposals(&decision).is_empty(), "{url}");
        }
        // A rule on the origin does not cover credentials in the URL.
        f.add("fetch", "https://docs.rs/*", Effect::Allow);
        let decision = f.decide(Control::Normal, &fetch("https://user@docs.rs/x"));
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
    }

    #[test]
    fn output_options_and_read_write_redirections_ask_under_bypass_and_allow_rules() {
        let f = fixture();
        let config = format!(
            "\"{}\"",
            crate::tools::relative_path_text(&f.root().join("config/config.json"))
        );
        f.add("bash", "*", Effect::Allow);
        f.add("bash", "sort *", Effect::Allow);
        for line in [
            format!("sort -o {config} in"),
            format!("sort --output={config} in"),
            format!("echo '{{}}' 1<> {config}"),
            format!("sort -o{config} in"),
            format!("if true; then sort -o{config} input; fi"),
        ] {
            for control in [Control::Normal, Control::Bypass] {
                let flows = Script::new(FlowAnswer::Allow, ProtectedCheck::Failed);
                let decision = f.decide_full(control, &bash(&line), 1, &flows);
                assert!(
                    matches!(&decision.verdict, Verdict::AskCaptain { always, .. } if always.is_empty()),
                    "{line} {decision:?}"
                );
                assert_eq!(flows.flow_calls.get(), 0, "{line}");
            }
        }
        // A plain read of it stays free of the floor.
        let decision = f.decide(Control::Bypass, &bash(&format!("sort {config}")));
        assert_eq!(run_by(&decision), Some(ApprovedBy::Bypass));
    }

    #[test]
    fn attached_output_to_a_credential_asks_under_bypass() {
        let f = fixture();
        f.add("bash", "*", Effect::Allow);
        for line in ["sort -o.env input", "if true; then sort -o.env input; fi"] {
            for control in [Control::Normal, Control::Bypass] {
                let decision = f.decide(control, &bash(line));
                assert!(
                    matches!(&decision.verdict, Verdict::AskCaptain { always, .. } if always.is_empty()),
                    "{line}"
                );
                assert!(
                    decision
                        .trace
                        .floor
                        .as_deref()
                        .unwrap()
                        .starts_with("credential")
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_below_the_flows_directory_needs_the_protected_check() {
        let f = fixture();
        let root = f.root();
        std::fs::create_dir_all(root.join("elsewhere")).unwrap();
        let inside = root.join("config/flows/custom.toml");
        std::os::unix::fs::symlink(root.join("elsewhere/custom.toml"), &inside).unwrap();
        f.add("write", "*", Effect::Allow);
        let write = file("write", &inside.display().to_string());
        for control in [Control::Normal, Control::Bypass] {
            let flows = Script::new(FlowAnswer::Allow, ProtectedCheck::Failed);
            let decision = f.decide_full(control, &write, 1, &flows);
            assert!(
                matches!(&decision.verdict, Verdict::AskCaptain { always, .. } if always.is_empty())
            );
            assert_eq!(flows.check_calls.get(), 1);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_cannot_be_resolved_asks_and_is_never_saved() {
        let f = fixture();
        let project = &f.cx.workspace;
        std::os::unix::fs::symlink(project.join("b"), project.join("a")).unwrap();
        std::os::unix::fs::symlink(project.join("a"), project.join("b")).unwrap();
        f.add("*", "*", Effect::Allow);
        for control in [Control::Normal, Control::Bypass] {
            for call in [file("write", "a/x"), file("read", "a/x"), bash("touch a/x")] {
                let decision = f.decide(control, &call);
                assert!(
                    matches!(&decision.verdict, Verdict::AskCaptain { always, .. } if always.is_empty()),
                    "{call:?}"
                );
                assert!(
                    decision
                        .trace
                        .floor
                        .as_deref()
                        .unwrap()
                        .starts_with("unresolved")
                );
            }
        }
        // Yolo skips the floor.
        let decision = f.decide(Control::Yolo, &file("write", "a/x"));
        assert_eq!(run_by(&decision), Some(ApprovedBy::Yolo));
    }

    #[test]
    fn mcp_and_other_tools_use_star_with_a_global_proposal() {
        let f = fixture();
        let tool = call("mcp__github__create_issue", json!({"title": "x"}));
        let always = proposals(&f.decide(Control::Normal, &tool));
        assert_eq!(
            always,
            vec![RuleProposal {
                action: "mcp__github__create_issue".into(),
                resource: "*".into(),
                scope: RuleScope::Global,
            }]
        );
        // An MCP tool is decided like any other: the allow rule runs it without
        // the flow, whose contradicting answer would deny it.
        f.add("mcp__github__create_issue", "*", Effect::Allow);
        let (decision, asked) = f.decide_with(Control::Normal, &tool, 1, FlowAnswer::Deny);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Rule));
        assert_eq!(asked, 0);
    }

    #[test]
    fn bypass_runs_what_no_rule_denies() {
        let f = fixture();
        f.add("bash", "git push *", Effect::Ask);
        let (decision, asked) = f.decide_with(
            Control::Bypass,
            &bash("git push origin main"),
            1,
            allow(FlowAnswer::Deny),
        );
        assert_eq!(run_by(&decision), Some(ApprovedBy::Bypass));
        assert_eq!(asked, 0);
    }

    #[test]
    fn flow_verdicts_and_the_rule_fallback() {
        let f = fixture();
        let call = bash("make check");
        let (decision, _) = f.decide_with(Control::Normal, &call, 1, allow(FlowAnswer::Allow));
        assert_eq!(run_by(&decision), Some(ApprovedBy::Flow));
        assert_eq!(decision.trace.flow_verdict, Some("allow"));
        let (decision, _) = f.decide_with(Control::Normal, &call, 1, allow(FlowAnswer::AskCaptain));
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
        let (decision, _) = f.decide_with(Control::Normal, &call, 1, allow(FlowAnswer::Deny));
        assert!(matches!(
            &decision.verdict,
            Verdict::Deny { rule: None, .. }
        ));
        // No verdict: no rule asks, an ask rule asks, an allow rule runs.
        let (decision, _) = f.decide_with(Control::Normal, &call, 1, FlowAnswer::ApplyRule);
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
        let ask = f.add("bash", "make *", Effect::Ask);
        let (decision, _) = f.decide_with(Control::Normal, &call, 1, FlowAnswer::ApplyRule);
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
        assert_eq!(decision.trace.rule_id, Some(ask.id));
        let allow_rule = f.add("bash", "make check *", Effect::Allow);
        let (decision, _) = f.decide_with(Control::Normal, &call, 1, FlowAnswer::ApplyRule);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Rule));
        assert_eq!(decision.trace.rule_id, Some(allow_rule.id));
        assert_eq!(decision.trace.effect, Some(Effect::Allow));
    }

    #[test]
    fn the_flow_sees_the_rule_result() {
        let f = fixture();
        let rule = f.add("bash", "make *", Effect::Allow);
        let flows = Script::new(FlowAnswer::AskCaptain, ProtectedCheck::Unavailable);
        f.decide_full(Control::Normal, &bash("make all"), 1, &flows);
        assert_eq!(flows.seen.get(), Some((RuleResult::Allow, Some(rule.id))));
    }

    #[test]
    fn doom_loop_counts_resets_and_bypass_skips_it() {
        let f = fixture();
        f.add("bash", "ls *", Effect::Allow);
        let call = bash("ls -la");
        let (decision, _) = f.decide_with(Control::Normal, &call, 2, FlowAnswer::ApplyRule);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Rule));
        let (decision, _) = f.decide_with(Control::Normal, &call, 3, FlowAnswer::ApplyRule);
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
        assert!(decision.trace.doom_loop);
        let (decision, _) = f.decide_with(Control::Bypass, &call, 3, FlowAnswer::ApplyRule);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Bypass));
        // A free read is stopped too.
        let read = file("read", "a.rs");
        let (decision, _) = f.decide_with(Control::Normal, &read, 3, FlowAnswer::ApplyRule);
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
        // A rule on the loop decides it.
        f.add("doom_loop", "bash", Effect::Allow);
        let (decision, _) = f.decide_with(Control::Normal, &call, 5, FlowAnswer::ApplyRule);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Rule));
        f.add("doom_loop", "bash", Effect::Deny);
        let (decision, _) = f.decide_with(Control::Bypass, &call, 5, FlowAnswer::ApplyRule);
        assert!(matches!(decision.verdict, Verdict::Deny { .. }));
    }

    #[test]
    fn a_written_deny_wins_over_a_failing_loop_lookup() {
        let f = fixture();
        f.add("bash", "rm *", Effect::Deny);
        *f.store.fail_action.lock().unwrap() = Some("doom_loop".into());
        let call = bash("rm -rf target");
        let (decision, asked) = f.decide_with(
            Control::Normal,
            &call,
            DOOM_LOOP_THRESHOLD,
            FlowAnswer::Allow,
        );
        assert!(
            matches!(decision.verdict, Verdict::Deny { rule: Some(_), .. }),
            "{decision:?}"
        );
        assert_eq!(asked, 0);
        // Without a deny the failed loop lookup still asks, in its place.
        let call = bash("ls -la");
        let (decision, _) = f.decide_with(
            Control::Normal,
            &call,
            DOOM_LOOP_THRESHOLD,
            FlowAnswer::Allow,
        );
        assert!(
            matches!(decision.verdict, Verdict::AskCaptain { .. }),
            "{decision:?}"
        );
    }

    #[test]
    fn the_tracker_counts_identical_calls_and_resets() {
        let mut tracker = DoomTracker::default();
        // Another result each time: for a tool that says nothing, a repeat stays a repeat.
        let results = std::cell::Cell::new(0);
        let result = |_: &str| {
            results.set(results.get() + 1);
            Some(results.get().to_string())
        };
        let a = bash("ls");
        let b = bash("ls -a");
        assert_eq!(tracker.observe(&a, false, result), 1);
        assert_eq!(tracker.observe(&a, false, result), 2);
        assert_eq!(tracker.observe(&a, false, result), 3);
        assert_eq!(tracker.observe(&b, false, result), 1);
        assert_eq!(tracker.observe(&a, false, result), 1);
        assert_eq!(tracker.observe(&file("read", "x"), false, result), 1);
        // Same arguments under another tool is a different call.
        let same_args = call("write", a.args.clone());
        assert_eq!(tracker.observe(&a, false, result), 1);
        assert_eq!(tracker.observe(&same_args, false, result), 1);
        assert_eq!(tracker.observe(&a, false, result), 1);
        assert_eq!(tracker.observe(&a, false, result), 2);
        tracker.new_turn();
        assert_eq!(tracker.observe(&a, false, result), 1);
    }

    #[test]
    fn a_call_that_brings_something_new_is_no_loop_when_its_tool_says_so() {
        let a = bash("next-batch");
        let counts = |results: &[&str]| {
            let mut tracker = DoomTracker::default();
            (0..=results.len())
                .map(|n| tracker.observe(&a, true, |_| Some(results[n - 1].into())))
                .collect::<Vec<_>>()
        };
        assert_eq!(counts(&["1", "2", "3", "4"]), [1, 2, 2, 2, 2]);
        // It moved, then stopped moving.
        // The count said to the owner is that of the calls.
        assert_eq!(counts(&["1", "2", "2"]), [1, 2, 2, 4]);
        assert_eq!(counts(&["1", "2", "3", "3", "3"]), [1, 2, 2, 2, 5, 6]);
        assert_eq!(counts(&["1", "1"]), [1, 2, 3]);
        // The refusal of the looping call is no progress.
        assert_eq!(counts(&["1", "1", "denied", "denied"]), [1, 2, 3, 4, 5]);
        let ever_new: Vec<String> = (1..=DOOM_LOOP_CEILING).map(|n| n.to_string()).collect();
        let ever_new: Vec<&str> = ever_new.iter().map(String::as_str).collect();
        let counted = counts(&ever_new);
        assert!(
            counted[..DOOM_LOOP_CEILING - 1]
                .iter()
                .all(|n| *n < DOOM_LOOP_THRESHOLD)
        );
        assert_eq!(
            counted[DOOM_LOOP_CEILING - 1..],
            [DOOM_LOOP_CEILING, DOOM_LOOP_CEILING + 1]
        );
    }

    #[test]
    fn a_rule_database_error_asks_the_captain() {
        let f = fixture();
        f.store
            .db()
            .execute_batch("DROP TABLE permission_rules")
            .unwrap();
        let decision = f.decide(Control::Bypass, &bash("ls"));
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
    }

    const GUARDED: Control = Control::Guarded {
        attended: true,
        harmless: false,
    };

    #[test]
    fn a_guarded_call_asks_only_for_what_is_dangerous_and_not_yet_allowed() {
        let f = fixture();
        let none = FlowAnswer::ApplyRule;
        for call in [
            bash("df -h"),
            file("write", "notes"),
            file("write", "../outside/notes"),
            file("read", "../outside/notes"),
            fetch("https://docs.rs"),
            call("task_create", json!({})),
        ] {
            let (decision, asked) = f.decide_with(GUARDED, &call, 1, none);
            assert_eq!(run_by(&decision), Some(ApprovedBy::Unflagged), "{call:?}");
            assert_eq!(asked, 0, "{call:?}");
        }
        let both = bash("rm y && systemctl restart x");
        let (decision, asked) = f.decide_with(GUARDED, &both, 1, none);
        let named: Vec<_> = proposals(&decision)
            .into_iter()
            .map(|r| r.resource)
            .collect();
        assert_eq!(
            (named, asked),
            (vec!["deletion".into(), "services".into()], 1)
        );
        // "Always" of one category leaves the other; no bash rule stands for it.
        f.add("bash", "*", Effect::Allow);
        f.add("danger", "deletion", Effect::Allow);
        let (decision, _) = f.decide_with(GUARDED, &both, 1, none);
        assert_eq!(proposals(&decision)[0].resource, "services");
        let (decision, _) = f.decide_with(GUARDED, &bash("rm y"), 1, none);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Rule));
        // The decision model may approve a dangerous call, never refuse it.
        let restart = bash("systemctl restart x");
        let (decision, _) = f.decide_with(GUARDED, &restart, 1, FlowAnswer::Allow);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Flow));
        let (decision, _) = f.decide_with(GUARDED, &restart, 1, FlowAnswer::Deny);
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
        let alone = Control::Guarded {
            attended: false,
            harmless: false,
        };
        let (decision, asked) = f.decide_with(alone, &restart, 1, FlowAnswer::Allow);
        assert!(matches!(decision.verdict, Verdict::AskCaptain { .. }));
        assert_eq!(asked, 0);
    }

    #[test]
    fn an_empty_string_in_a_line_that_cannot_be_read_asks_nothing_of_a_guarded_call() {
        let f = fixture();
        for line in [
            "python3 <<EOF\nprint('')\nEOF",
            "if [ \"$x\" = \"\" ]; then echo a; fi",
        ] {
            let (decision, _) = f.decide_with(GUARDED, &bash(line), 1, FlowAnswer::ApplyRule);
            assert_eq!(run_by(&decision), Some(ApprovedBy::Unflagged), "{line}");
            // `nav` keeps asking about a word it cannot resolve.
            let normal = f.decide(Control::Normal, &bash(line));
            assert_eq!(
                normal.trace.floor.as_deref(),
                Some("unresolved: "),
                "{line}"
            );
        }
    }

    // Only a Linux host names folders: a Windows path does not survive a shell line.
    #[cfg(unix)]
    #[test]
    fn a_shell_line_is_asked_before_changing_the_hosts_folders() {
        let mut f = fixture();
        let host = f.dir.path().canonicalize().unwrap().join("host");
        std::fs::create_dir_all(host.join("personas")).unwrap();
        f.cx.host = Some(floor::HostFolders {
            protected: vec![host.clone()],
            own: f.cx.workspace.clone(),
        });
        let at = host.display();
        for line in [
            format!("sed -i s/a/b/ {at}/models.json"),
            format!("echo x > {at}/personas/budget.md"),
            format!("cp notes {at}/engine.db"),
            format!("tee {at}/persona-mcp.json"),
            format!("cd {at} && sed -i s/a/b/ models.json"),
            // The `cd` of a subshell, which the split line does not tell from another.
            format!("cd {at} && (cd /tmp); sed -i s/a/b/ settings.json"),
            "sed -i s/a/b/ $HOME/../host/models.json".into(),
            "echo x > \"${HOME}\"/../host/models.json".into(),
            "cd $HOME/../host && sed -i s/a/b/ models.json".into(),
            "tee $PWD/../host/models.json".into(),
            // WithNav's own file, named to a program that is no known writer.
            "rsync -a saved.json $HOME/../config/config.json".into(),
        ] {
            let (decision, _) = f.decide_with(GUARDED, &bash(&line), 1, FlowAnswer::Allow);
            assert!(
                matches!(&decision.verdict, Verdict::AskCaptain { always, .. } if always.is_empty()),
                "{line} {decision:?}"
            );
        }
        // Only recognised writes are stopped: naming a folder is how it is read.
        for line in [
            format!("cat {at}/models.json && du -sh {at}"),
            format!("cp {at}/models.json notes"),
            format!("tar czf notes.tgz {at}"),
            format!("rsync -a {at}/ copy/"),
            format!("python3 -m json.tool {at}/models.json"),
            format!("sqlite3 {at}/engine.db 'SELECT 1'"),
            format!("cd {at} && git status"),
            format!("cd {at} && git status 2>&1 >&2 2>&-"),
            format!("for f in a b; do python3 -m json.tool {at}/$f; done"),
        ] {
            let (decision, _) = f.decide_with(GUARDED, &bash(&line), 1, FlowAnswer::ApplyRule);
            assert_eq!(run_by(&decision), Some(ApprovedBy::Unflagged), "{line}");
        }
    }

    // Only a Linux host names folders: a Windows path does not survive a shell line.
    #[cfg(unix)]
    #[test]
    fn a_question_after_a_cd_names_the_file_not_the_script() {
        let mut f = fixture();
        let host = f.dir.path().canonicalize().unwrap().join("host");
        std::fs::create_dir_all(&host).unwrap();
        f.cx.host = Some(floor::HostFolders {
            protected: vec![host.clone()],
            own: f.cx.workspace.clone(),
        });
        let line = bash(&format!(
            "cd {} && sed -i s/a/b/ models.json",
            host.display()
        ));
        let (decision, _) = f.decide_with(GUARDED, &line, 1, FlowAnswer::Allow);
        let Verdict::AskCaptain { reason, .. } = &decision.verdict else {
            panic!("{decision:?}");
        };
        assert!(reason.starts_with("models.json is "), "{reason}");
    }

    #[test]
    fn dd_asks_for_a_secret_it_reads_or_writes_and_for_no_ordinary_file() {
        let f = fixture();
        for line in [
            "dd if=.env of=copie",
            "sudo dd of=.env if=notes",
            "for x in a; do dd if=.env of=copie; done",
        ] {
            let (decision, _) = f.decide_with(GUARDED, &bash(line), 1, FlowAnswer::Allow);
            assert!(
                matches!(&decision.verdict, Verdict::AskCaptain { always, .. } if always.is_empty()),
                "{line} {decision:?}"
            );
        }
        let ordinary = bash("dd if=notes of=copie bs=1M");
        let (decision, _) = f.decide_with(GUARDED, &ordinary, 1, FlowAnswer::ApplyRule);
        assert_eq!(run_by(&decision), Some(ApprovedBy::Unflagged));
    }

    #[test]
    fn a_guarded_call_keeps_written_rules_and_catastrophes() {
        let f = fixture();
        f.add("danger", "deletion", Effect::Allow);
        f.add("bash", "df *", Effect::Ask);
        for line in ["df -h", "rm ~/.ssh/id_ed25519"] {
            let (decision, asked) = f.decide_with(GUARDED, &bash(line), 1, FlowAnswer::Allow);
            assert!(
                matches!(&decision.verdict, Verdict::AskCaptain { always, .. } if always.is_empty()),
                "{line} {decision:?}"
            );
            assert_eq!(asked, 0, "{line}");
        }
        let (decision, _) = f.decide_with(GUARDED, &bash("rm -rf /"), 1, FlowAnswer::Allow);
        assert!(matches!(decision.verdict, Verdict::Deny { rule: None, .. }));
        // A written deny holds for a read inside the folder.
        let notes = f.cx.workspace.join("notes");
        f.add("read", &literal(&notes.to_string_lossy()), Effect::Deny);
        let (decision, _) = f.decide_with(GUARDED, &file("read", "notes"), 1, FlowAnswer::Allow);
        assert!(matches!(decision.verdict, Verdict::Deny { .. }));
    }

    #[test]
    fn the_trace_records_per_command_matches() {
        let f = fixture();
        let rule = f.add("bash", "git status *", Effect::Allow);
        let decision = f.decide(Control::Normal, &bash("git status && ls"));
        let matches = decision.trace.command_matches.as_array().unwrap();
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0]["rule_id"], rule.id);
        assert!(matches[1]["rule_id"].is_null());
    }

    #[test]
    fn pattern_matching_follows_the_rule_language() {
        assert!(pattern_matches("*", "bash"));
        assert!(pattern_matches("ba*", "bash"));
        assert!(pattern_matches("a\\*b", "a*b"));
        assert!(!pattern_matches("a\\*b", "axb"));
        assert!(!pattern_matches("bash", "bashx"));
    }

    impl Fixture {
        fn unchanged(&self, call: &ToolCall, repeats: usize, rule_id: Option<i64>) -> bool {
            let commands = match call.name.as_str() {
                "bash" => split(call.args["command"].as_str().unwrap()),
                _ => Vec::new(),
            };
            lookup(&Input {
                control: Control::Normal,
                call,
                commands: &commands,
                cx: &self.cx,
                store: Some(&self.store),
                agent: "build",
                caller: None,
                repeats,
                validated: false,
                bound: None,
            })
            .unwrap()
            .unchanged_since_question(rule_id)
        }
    }

    // A call the parallel review allowed runs on its word only when what the question read is
    // still there: the same matching rule, no floor, no loop deny. Each change below sends it
    // back through the whole decision.
    #[test]
    fn a_different_matching_rule_since_the_question_is_a_change() {
        let f = fixture();
        let push = bash("git push origin main");
        assert!(f.unchanged(&push, 1, None));
        let rule = f.add("bash", "git push *", Effect::Ask);
        assert!(!f.unchanged(&push, 1, None), "a rule now matches");
        assert!(
            f.unchanged(&push, 1, Some(rule.id)),
            "the rule of the question"
        );
        let narrower = f.add("bash", "git push origin *", Effect::Ask);
        assert!(
            !f.unchanged(&push, 1, Some(rule.id)),
            "another rule matches now"
        );
        assert!(f.unchanged(&push, 1, Some(narrower.id)));
    }

    #[cfg(unix)]
    #[test]
    fn a_floor_that_appears_since_the_question_is_a_change() {
        let f = fixture();
        let link = f.root().join("project/key");
        let read = file("read", &link.display().to_string());
        assert!(
            f.unchanged(&read, 1, None),
            "a missing project file has no floor"
        );
        std::os::unix::fs::symlink(f.root().join("home/.ssh/id_ed25519"), &link).unwrap();
        assert!(
            !f.unchanged(&read, 1, None),
            "the path now names a credential"
        );
    }

    #[test]
    fn a_loop_deny_since_the_question_is_a_change() {
        let f = fixture();
        let push = bash("git push origin main");
        assert!(f.unchanged(&push, DOOM_LOOP_THRESHOLD, None));
        f.add("doom_loop", "bash", Effect::Deny);
        assert!(!f.unchanged(&push, DOOM_LOOP_THRESHOLD, None));
        assert!(
            f.unchanged(&push, 1, None),
            "below the threshold the loop is not read"
        );
    }
}
