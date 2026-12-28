//! The steps in execution order: what each may read, what its arms see and which outputs every
//! route has written.

use std::collections::{BTreeMap, HashSet};

use super::{Context, Diagnostic, diag, steps, tasks};
use crate::canonical::pointer;
use crate::definitions::blocks;
use crate::definitions::workflow::{Loop, Schedule, Step, StepKind, Task, Workflow};
use crate::n0::{check, schema, syntax};

/// The names visible to an expression, with their types. `event` and a step's result appear here
/// once the step that writes them has run.
pub(super) type Scope = BTreeMap<String, schema::Type>;

/// The outputs written before a step, by name: `true` when every route to it wrote the output,
/// `false` when only some did. Writing a name already here would write it twice on some route.
pub(super) type Writes = BTreeMap<String, bool>;

/// One step being checked: where it is written and what it may read.
pub(super) struct At<'a> {
    pub path: String,
    pub id: &'a str,
    pub scope: &'a Scope,
    pub errors: &'a mut Vec<Diagnostic>,
}

impl At<'_> {
    /// Refuse the step's field at `field`, a JSON Pointer from the step.
    pub fn refuse(&mut self, code: &'static str, field: &str, message: &str) {
        let path = format!("{}{field}", self.path);
        self.errors.push(diag(code, &path, Some(self.id), message));
    }

    /// The type of the value the expression at `field` gives, or `None` once its refusal is
    /// recorded.
    pub fn value(&mut self, field: &str, text: &str) -> Option<schema::Type> {
        self.checked(field, text, |ast, scope| check::check(ast, scope))
    }

    fn checked<T>(
        &mut self,
        field: &str,
        text: &str,
        check: impl Fn(&syntax::Expr, &check::Scope) -> Result<T, crate::n0::diagnostics::Diagnostic>,
    ) -> Option<T> {
        let parsed = syntax::parse(text, &syntax::Limits::default());
        if !self.scope.contains_key("event")
            && parsed.as_ref().is_ok_and(|ast| reads_name(ast, "event"))
        {
            self.refuse(
                "event_schema_unavailable",
                field,
                "the event can be read only by a workflow subscribed to exactly one approved kind with a payload schema, or by a call-only workflow whose callable input declares its payload",
            );
            return None;
        }
        let checked = parsed.and_then(|ast| check(&ast, &check::Scope::new(self.scope.clone())?));
        match checked {
            Ok(checked) => Some(checked),
            Err(error) => {
                let message = format!(
                    "{} (expression bytes {}..{})",
                    error.message, error.span.start, error.span.end
                );
                self.refuse(error.code.as_str(), field, &message);
                None
            }
        }
    }

    /// [`Self::value`], refusing with `code` a type `accepts` does not take.
    pub fn expect(
        &mut self,
        field: &str,
        text: &str,
        accepts: impl Fn(&schema::Type) -> bool,
        code: &'static str,
        message: &str,
    ) -> Option<schema::Type> {
        let ty = self.value(field, text)?;
        if !accepts(&ty) {
            self.refuse(code, field, message);
            return None;
        }
        Some(ty)
    }
}

/// Whether `expr` reads the visible value `name` anywhere in its tree.
fn reads_name(expr: &syntax::Expr, name: &str) -> bool {
    matches!(&expr.kind, syntax::Kind::Name(n) if n == name)
        || expr
            .children()
            .into_iter()
            .any(|child| reads_name(child, name))
}

/// Whether a value of this type is text.
pub(super) fn textual(ty: &schema::Type) -> bool {
    matches!(ty, schema::Type::Str | schema::Type::Enum(_))
}

/// Whether a value of this type is one a task's data or an argument may hold: text, a number, a
/// truth value, or None.
pub(super) fn scalar(ty: &schema::Type) -> bool {
    match ty {
        schema::Type::Optional(inner) => scalar(inner),
        schema::Type::None | schema::Type::Bool | schema::Type::Int | schema::Type::Number => true,
        ty => textual(ty),
    }
}

/// What every step of one workflow is checked against, and what the walk has met.
struct Walk<'a> {
    workflow: &'a Workflow,
    context: &'a Context<'a>,
    callees: &'a BTreeMap<&'a str, Workflow>,
    /// The id of every step of the workflow: no binding may take one.
    step_ids: HashSet<&'a str>,
    met: HashSet<&'a str>,
    errors: &'a mut Vec<Diagnostic>,
}

/// Check every step of `workflow` in order, and give the outputs its routes write.
pub(super) fn validate(
    workflow: &Workflow,
    context: &Context<'_>,
    callees: &BTreeMap<&str, Workflow>,
    errors: &mut Vec<Diagnostic>,
) -> Writes {
    let all = blocks::all(&workflow.steps);
    let loops = all.iter().filter(|s| matches!(s.kind, StepKind::Loop(_)));
    if loops.count() > 1 {
        errors.push(diag(
            "multiple_loops",
            "/steps",
            None,
            "only one loop is supported",
        ));
    }
    let mut walk = Walk {
        step_ids: all.iter().map(|step| step.id.as_str()).collect(),
        workflow,
        context,
        callees,
        met: HashSet::new(),
        errors,
    };
    walk.bindings(&all);
    let mut writes = Writes::new();
    let scope = event_scope(workflow, context);
    walk.block(&workflow.steps, "/steps", &scope, false, &mut writes);
    writes
}

/// `event` as expressions see it: an object whose `payload` has the subscribed kind's approved
/// schema, or the callable input schema for a call-only workflow, or nothing when that schema is
/// missing or ambiguous.
fn event_scope(workflow: &Workflow, context: &Context<'_>) -> Scope {
    let payload = match workflow.subscribe.as_slice() {
        [] => workflow.callable.as_ref().map(|callable| &*callable.input),
        [subscription] => context
            .event_schemas
            .iter()
            .find(|(approved, _)| *approved == subscription.event)
            .map(|(_, schema)| *schema),
        _ => None,
    };
    payload
        .and_then(|payload| schema::from_schema(payload).ok())
        .map(|payload| {
            let fields = BTreeMap::from([("payload".to_owned(), payload)]);
            ("event".to_owned(), schema::Type::Object(fields))
        })
        .into_iter()
        .collect()
}

impl<'a> Walk<'a> {
    /// A loop's binding and a decision's answer names become names of their own: none may be one
    /// the language or a step already holds.
    fn bindings(&mut self, all: &[&Step]) {
        let free = |name: &str| {
            blocks::readable(name)
                && !check::RESERVED.contains(&name)
                && !self.step_ids.contains(name)
        };
        for step in all {
            match &step.kind {
                StepKind::Loop(repeat) if !free(&repeat.binding) => self.errors.push(diag(
                    "invalid_loop_binding",
                    "/steps",
                    Some(&step.id),
                    "loop binding must be a non-reserved identifier distinct from every step id",
                )),
                StepKind::Decide(decide) => {
                    for _ in decide.answers.keys().filter(|n| *n != "unsure" && !free(n)) {
                        self.errors.push(diag(
                            "invalid_answer_name",
                            "/steps",
                            Some(&step.id),
                            "answer name must be a non-reserved identifier distinct from all step ids",
                        ));
                    }
                }
                _ => {}
            }
        }
    }

    /// Check `block`'s steps in order. Each step reads what `outer` sees plus the results of the
    /// earlier steps of this block; what this block's steps expose ends with it, so a result
    /// written inside an arm is never readable after the branch.
    fn block(
        &mut self,
        block: &'a [Step],
        path: &str,
        outer: &Scope,
        in_loop: bool,
        writes: &mut Writes,
    ) {
        let mut visible = outer.clone();
        for (index, step) in block.iter().enumerate() {
            let path = pointer(path, &index.to_string());
            self.identity(step, &path, in_loop);
            self.step(step, &path, &visible, in_loop, writes);
            self.expose_after(&mut visible, step);
        }
    }

    /// A step's id, and whether its kind may stand where it is.
    fn identity(&mut self, step: &'a Step, path: &str, in_loop: bool) {
        let mut at = At {
            path: path.to_owned(),
            id: &step.id,
            scope: &Scope::new(),
            errors: self.errors,
        };
        // An output is written once per run, a `find_tasks` result is route-scoped, an `agent`
        // turn can outlive the run's claim, and a run's position carries a single iteration
        // number, so a loop inside a loop has no place to record its own.
        if in_loop
            && matches!(
                step.kind,
                StepKind::Output(_)
                    | StepKind::FindTasks(_)
                    | StepKind::Agent(_)
                    | StepKind::Loop(_)
                    | StepKind::Call(_)
                    | StepKind::Schedule(_)
            )
        {
            let message = format!(
                "step kind `{}` is not allowed in a loop body",
                step.kind.name()
            );
            at.refuse("loop_body_step", "", &message);
        }
        if step.id == "event" {
            at.refuse("reserved_step_id", "/id", "step ID is reserved");
        }
        let id = step.id.bytes().enumerate();
        let identifier = !step.id.is_empty()
            && id.clone().all(|(i, b)| {
                b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit())
            });
        if !identifier {
            at.refuse(
                "invalid_step_id",
                "/id",
                "step ID is not a supported identifier",
            );
        }
        if !self.met.insert(&step.id) {
            at.refuse("duplicate_step_id", "/id", "step ID is not unique");
        }
    }

    /// What `step` itself reads and writes, then its arms.
    fn step(
        &mut self,
        step: &'a Step,
        path: &str,
        visible: &Scope,
        in_loop: bool,
        writes: &mut Writes,
    ) {
        let mut at = At {
            path: path.to_owned(),
            id: &step.id,
            scope: visible,
            errors: self.errors,
        };
        match &step.kind {
            StepKind::Output(values) => {
                steps::output(&mut at, values, &self.workflow.outputs, writes)
            }
            StepKind::Tool(tool) => steps::tool(&mut at, tool, self.context.tools),
            StepKind::Agent(agent) => steps::agent(
                &mut at,
                agent,
                self.context.tools,
                self.callees,
                &self.workflow.persona,
            ),
            StepKind::Transform(transform) => steps::transform(&mut at, transform),
            StepKind::Seen(seen) => steps::seen(&mut at, seen),
            StepKind::Call(call) => steps::call(&mut at, call, self.callees),
            StepKind::Schedule(Schedule::At(instant)) => steps::instant(&mut at, instant),
            StepKind::Schedule(Schedule::InMinutes(_)) => {}
            StepKind::Task(Task::Create(create)) => tasks::create(&mut at, create),
            StepKind::Task(Task::Find(find)) => tasks::criteria(&mut at, "/task/find", find),
            StepKind::Task(Task::Update(update)) => tasks::update(&mut at, update),
            StepKind::If(branch) => {
                let holds = at
                    .checked("/if", &branch.condition, |ast, scope| {
                        check::check_condition(ast, scope)
                    })
                    .is_some();
                // The condition's value is committed before either arm runs: both arms read it.
                let inside = self.exposing(visible, step);
                self.arms(step, path, in_loop, writes, |arm| {
                    let mut scope = inside.clone();
                    if arm == "then" && holds {
                        narrow_condition(&mut scope, &branch.condition);
                    }
                    scope
                });
            }
            StepKind::Loop(repeat) => self.repeat(step, repeat, path, visible, writes),
            StepKind::Decide(decide) => {
                steps::decide(&mut at, decide, self.context.priced_models);
                let inside = self.exposing(visible, step);
                self.arms(step, path, in_loop, writes, |_| inside.clone());
            }
            StepKind::Ask(ask) => {
                let item = steps::ask(&mut at, ask);
                self.arms(step, path, in_loop, writes, |arm| {
                    chosen(visible, step, arm, item.as_ref())
                });
            }
            StepKind::FindTasks(find) => {
                tasks::criteria(&mut at, "/find_tasks", &find.criteria);
                let found = self.exposing(visible, step);
                self.arms(step, path, in_loop, writes, |arm| {
                    if arm == "one" { &found } else { visible }.clone()
                });
            }
        }
    }

    /// Walk each arm of `step` in the scope `scope` gives it: an output is written on every route
    /// after the step only when every arm wrote it on every route.
    fn arms(
        &mut self,
        step: &'a Step,
        path: &str,
        in_loop: bool,
        writes: &mut Writes,
        scope: impl Fn(&str) -> Scope,
    ) {
        let written: Vec<Writes> = step
            .arms()
            .into_iter()
            .map(|arm| {
                let mut writes = writes.clone();
                let path = format!("{path}{}", arm.path);
                self.block(arm.steps, &path, &scope(arm.name), in_loop, &mut writes);
                writes
            })
            .collect();
        for name in written.iter().flat_map(BTreeMap::keys) {
            let everywhere = written.iter().all(|arm| arm.get(name) == Some(&true));
            writes.insert(name.clone(), everywhere);
        }
    }

    /// A loop's body reads one item of its list under the loop's binding. What it writes stays
    /// in it.
    fn repeat(
        &mut self,
        step: &'a Step,
        repeat: &'a Loop,
        path: &str,
        visible: &Scope,
        writes: &mut Writes,
    ) {
        let mut at = At {
            path: path.to_owned(),
            id: &step.id,
            scope: visible,
            errors: self.errors,
        };
        let list = at.expect(
            "/loop/over",
            &repeat.over,
            |ty| matches!(ty, schema::Type::List(_)),
            "loop_over_type",
            "loop over must be a non-optional list",
        );
        if visible.contains_key(&repeat.binding) {
            at.refuse(
                "invalid_loop_binding",
                "/loop/as",
                "loop binding shadows a visible name",
            );
        }
        let mut body = visible.clone();
        if let Some(schema::Type::List(item)) = list {
            body.insert(repeat.binding.clone(), *item);
        }
        let path = format!("{path}/loop/do");
        self.block(&repeat.body, &path, &body, true, &mut writes.clone());
    }

    /// `visible` with `step`'s committed result readable under its id, when it has a readable
    /// result and the name is free.
    fn exposing(&self, visible: &Scope, step: &Step) -> Scope {
        let mut scope = visible.clone();
        if let Some(result) = blocks::result_type(step, &self.workflow.outputs) {
            scope.entry(step.id.clone()).or_insert(result);
        }
        scope
    }

    /// What the steps after `step` read of it. A loop leaves the list of each of its body's
    /// results; a routed search leaves nothing outside its `one` arm.
    fn expose_after(&self, visible: &mut Scope, step: &Step) {
        if let StepKind::Loop(repeat) = &step.kind {
            for body in &repeat.body {
                if !matches!(body.kind, StepKind::FindTasks(_))
                    && let Some(ty) = blocks::result_type(body, &self.workflow.outputs)
                {
                    visible.insert(body.id.clone(), schema::Type::List(Box::new(ty)));
                }
            }
        }
        if matches!(step.kind, StepKind::FindTasks(_)) {
            return;
        }
        *visible = self.exposing(visible, step);
        if let StepKind::Call(call) = &step.kind
            && blocks::readable(&step.id)
            && let Some(callee) = self.callees.get(call.workflow.as_str())
        {
            let fields = callee
                .outputs
                .iter()
                .map(|(name, output)| (name.clone(), output.kind.ty()))
                .collect();
            let outputs = BTreeMap::from([("outputs".to_owned(), schema::Type::Object(fields))]);
            visible
                .entry(step.id.clone())
                .or_insert(schema::Type::Object(outputs));
        }
    }
}

/// What the arm `arm` of an `ask` step reads: the item taken from its list, under the step's id,
/// where one was taken and nowhere else.
fn chosen(visible: &Scope, step: &Step, arm: &str, item: Option<&schema::Type>) -> Scope {
    let mut scope = visible.clone();
    if arm == "chosen"
        && blocks::readable(&step.id)
        && let Some(item) = item
    {
        let chosen = BTreeMap::from([("item".to_owned(), item.clone())]);
        scope
            .entry(step.id.clone())
            .or_insert(schema::Type::Object(chosen));
    }
    scope
}

/// In the arm a condition `x is not None` opens, `x` is no longer optional.
fn narrow_condition(visible: &mut Scope, condition: &str) {
    fn path(expr: &syntax::Expr) -> Option<Vec<String>> {
        match &expr.kind {
            syntax::Kind::Name(name) => Some(vec![name.clone()]),
            syntax::Kind::Attribute(base, name) => {
                let mut parts = path(base)?;
                parts.push(name.clone());
                Some(parts)
            }
            _ => None,
        }
    }
    fn narrow(ty: &mut schema::Type, parts: &[String]) {
        if parts.is_empty() {
            if let schema::Type::Optional(inner) = ty {
                *ty = *inner.clone();
            }
        } else if let schema::Type::Object(fields) = ty
            && let Some(next) = fields.get_mut(&parts[0])
        {
            narrow(next, &parts[1..]);
        }
    }
    let Ok(ast) = syntax::parse(condition, &syntax::Limits::default()) else {
        return;
    };
    let syntax::Kind::Compare(left, comparisons) = &ast.kind else {
        return;
    };
    let [(syntax::CmpOp::IsNot, right)] = comparisons.as_slice() else {
        return;
    };
    if !matches!(right.kind, syntax::Kind::None) {
        return;
    }
    let Some(parts) = path(left) else { return };
    if let Some(ty) = parts.first().and_then(|name| visible.get_mut(name)) {
        narrow(ty, &parts[1..]);
    }
}
