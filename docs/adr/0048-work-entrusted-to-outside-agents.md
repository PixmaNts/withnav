# The Coordinator entrusts work to an outside agent, once

Date: 2026-12-25

Status: Accepted.
Related: [0029](0029-automatic-tasks.md). Implemented on `feat/bosco-acp-work`.

## Context

Bosco declares outside agents that speak the Agent Client Protocol. The owner wants the
Coordinator to give them work. Such an agent runs where the owner declared it, calls its own
model with its own account and keeps its own rules. Bosco cannot take back what it did, and once
the link is lost it cannot know what it did.

## Decision

- **A right of the persona.** `agents: [id]` in the definition, offered on the Coordinator only,
  read at each call. No tool group grants `agent_delegate`. A persona whose « N'utiliser que ce
  modèle » is set entrusts nothing: the agent calls another model.
- **A board task that stays with the persona.** The task is assigned to the Coordinator; a table
  of its own, `task_agent`, says to whom the work was given. A new kind of assignee would have
  meant rebuilding `task` and every rule that reads it, for a row that only says who does it.
- **In the background, one per agent.** The call returns the task's id. One write creates the
  task, starts it and refuses a second running work of the same agent.
- **A renewed lock.** 30 minutes of work, but a wait for the owner's permission has no bound
  here, so no fixed lease fits. The run renews a short lock while it lives, in the same task as
  the run: a run that dies stops renewing and the board's sweep fails its task. A run whose
  renewal is refused stops its agent. The sweep leaves the tasks whose run is alive in the
  process, whatever their lock says: a machine that slept past a lease loses nothing.
- **Bypass by default.** Bosco sets an agent that offers a mode without questions to that mode,
  because its normal mode asks too often (owner, 2026-12-25). The owner chooses another mode on the
  agent's sheet.
- **Never again.** The agent may have acted. No claim, relaunch, reopening or automatic start
  takes a task that has a `task_agent` row; a restart or a lost worker fails it as « résultat
  inconnu ». To ask again, the owner asks in conversation, which makes a new task.
- **Untrusted answer.** The task is marked as holding outside text.

## Consequences

- The owner talking to an outside agent directly, in a conversation, is not built: it waits for real
  use (owner, 2026-12-25).
- A stop or a deadline the agent did not confirm only killed the process here: over SSH the work
  may go on, and the task says so.
- The call follows the ordinary permission flow, exactly as `persona_delegate`: the owner's
  rule decides it, else the « Décision » model may allow a call he asked for without a card,
  else he is asked.
- A permission question of the agent is put to the owner, on the task's page and in his private
  Telegram chat: allow once (the single `allow_once` option, never « always », which would be the
  agent's rule and not Bosco's) or refuse. A call not shown whole can only be refused, and one the agent changes while its question waits is refused. The
  question lives in memory with its run and takes one answer: withdrawn, run ended or restart, it
  is gone and nothing later grants it. Without an answer within a day it is refused and the
  work goes on. The task keeps a bounded record of the answers;
  a Bosco that is killed outright loses that record with the run.
