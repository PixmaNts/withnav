// The shapes the web app reads and writes. They follow the state model of
// docs/design/ASSISTANT.md ("Interactions and state"): one decision record answered once,
// withdrawn decisions, items closed by their own condition, silent suggestion expiry and
// per-source health with `last_ok_at`. The mock in ./mock serves them today; the HTTP API of
// `crates/assistant` replaces it behind the same functions (see ./client.ts).
//
// Times are ISO 8601 strings with an offset. Domain prose (a status line, what we wait for, a
// fact's value) arrives as text written by the persona that owns the item; the UI never builds it.

export type PersonaId = "coord" | "budget" | "ops" | "shop";

/** Who an event, a handoff or a next move belongs to. */
export type Actor =
  | { kind: "persona"; id: PersonaId }
  | { kind: "owner" }
  | { kind: "source"; label: string }
  | { kind: "outside"; label: string }
  | { kind: "nobody" };

/** Icon names the UI maps to Phosphor icons; unknown names fall back to a dot. */
export type IconName =
  | "check" | "x" | "clock" | "alert" | "question" | "info" | "receipt" | "tag" | "server" | "mail"
  | "calendar" | "list" | "flow" | "users" | "send" | "bolt" | "diamond" | "wait" | "bell" | "plus"
  | "call" | "trash" | "shield" | "refresh" | "message" | "doc" | "record";

export interface Clock {
  /** The assistant's "now"; the mock moves it with its simulated clock. */
  now: string;
  time_zone: string;
}

export interface Persona {
  id: PersonaId;
  name: string;
  /** Telegram topic the persona talks in, e.g. "Budget". */
  topic: string;
  role: string;
  without_asking: string[];
  asks_first: string[];
  workflows: string[];
  open_items: number;
}

// ---------- Work ----------

/** Who has the next move; Home groups by this and nothing else. */
export type WorkGroup = "you" | "team" | "outside" | "watching" | "done";
export type Tone = "accent" | "ok" | "neutral" | "warn" | "bad";

export interface EvidenceRef {
  icon: IconName;
  title: string;
  sub: string;
  /** A link to the run or workflow that explains the item. */
  link?: { kind: "run" | "workflow"; workflow_id: string; label: string };
}

export interface Handoff {
  at: string | null;
  /** Free label when the time is a span ("19–30 Nov"); shown instead of `at`. */
  at_label?: string;
  actor: Actor;
  text: string;
}

export interface ItemAction {
  id: string;
  label: string;
  variant: "primary" | "default" | "ghost";
}

export type DomainBlock =
  | {
      kind: "watch";
      target: number;
      currency: string;
      history: { label: string; price: number }[];
      offers: { title: string; state: "active" | "expired" | "dismissed"; state_label: string; sub: string }[];
    }
  | {
      kind: "incident";
      checks: { ok: boolean | null; text: string; sub: string; at: string }[];
      /** The repair Ops proposes; answered through `decision_id`. */
      proposal: { command: string; why: string; mandate: string; risk: string; decision_id: string; footer: string } | null;
      outcome: { title: string; text: string; tone: "ok" | "muted"; checks: string[] } | null;
    };

export interface WorkItem {
  id: string;
  icon: IconName;
  title: string;
  domain: string;
  persona: PersonaId;
  workflow: { id: string; name: string } | null;
  created_label: string;
  group: WorkGroup;
  status: string;
  tone: Tone;
  next: Actor;
  next_label: string;
  waiting: string;
  why: string;
  when_label: string;
  /** One line for the team list on Home. */
  short: string;
  facts_title: string;
  facts: { key: string; value: string; highlight?: boolean }[];
  domain_block: DomainBlock | null;
  evidence: EvidenceRef[];
  handoffs: Handoff[];
  actions: ItemAction[];
  updated_at: string;
}

// ---------- Decisions ----------

export type DecisionKind = "your_move" | "question" | "approval";
export type Surface = "web" | "telegram";

export interface DecisionOption {
  id: string;
  label: string;
  sub?: string;
  variant: "primary" | "default" | "choice";
}

/**
 * One question the owner answers in one gesture, from the web or Telegram. One record: the
 * first valid answer closes it everywhere. A moot question is withdrawn with its reason, never
 * left with a dead button.
 */
export interface Decision {
  id: string;
  kind: DecisionKind;
  asker: PersonaId;
  domain: string;
  item_id: string;
  title: string;
  context: string;
  evidence: { icon: IconName; text: string; bad?: boolean }[];
  options: DecisionOption[];
  /** Where else it was asked, e.g. "Telegram › Budget"; null when only on the web. */
  also_asked_in: string | null;
  footer: string;
  footer_icon: IconName;
  when_label: string;
  asked_at: string;
  state: "open" | "answered" | "withdrawn";
  answer: { option_id: string; label: string; via: Surface; at: string } | null;
  withdrawn: { reason: string; at: string | null } | null;
  /** What the answer did, written by the asker: the acknowledgement line under the answer. */
  outcome: { text: string; sub: string; tone: "ok" | "muted" } | null;
  /** The answer can still be taken back (e.g. "Marked paid · Undo"). */
  undoable: boolean;
  closed_at: string | null;
  /** Other items the question is about (a receipt that may belong to either of two bills). */
  related_item_ids: string[];
}

// ---------- Suggestions, activity, sources ----------

export interface Suggestion {
  id: string;
  item_id: string;
  persona: PersonaId;
  title: string;
  price?: string;
  context: string;
  from_label: string;
  expires_at: string;
  expires_label: string;
  state: "active" | "dismissed" | "expired";
  link: string | null;
  /** Shown after it leaves Today, e.g. "The bike watch continues." */
  after_text: string;
}

export interface Activity {
  id: string;
  at: string;
  actor: Actor;
  icon: IconName;
  text: string;
  /** A routine activity (a passing backup check, a sent digest): hidden by default. */
  routine: boolean;
  item_id: string | null;
}

export interface Source {
  id: string;
  label: string;
  /** The address behind a user label, e.g. the mailbox address. */
  address: string | null;
  state: "ok" | "couldnt_check";
  checked_at: string | null;
  last_ok_at: string | null;
  /** "nothing new", "photo-sync down", "3 shops". */
  summary: string;
  detail: string | null;
  fix: { id: string; label: string } | null;
}

// ---------- Workflows ----------

export type WorkflowState = "active" | "failing" | "draft" | "paused";
export type StepKind = "event" | "flow" | "create" | "schedule" | "wait" | "call" | "act" | "record" | "ask";

export interface WorkflowStep {
  kind: StepKind;
  title: string;
  sub: string;
  tag?: { text: string; tone: "accent" | "warn" };
  link?: "decision-flow";
}

export interface Workflow {
  id: string;
  name: string;
  persona: PersonaId;
  state: WorkflowState;
  version: string;
  trigger: string;
  last_run: string;
  file: string;
  permissions: { may: { text: string; new?: boolean }[]; never: string[] };
  steps: WorkflowStep[];
  has_graph: boolean;
  no_graph_text: string | null;
}

export interface Run {
  id: string;
  when_label: string;
  title: string;
  path: string;
  status: "completed" | "waiting" | "failed" | "passed";
  item_id: string | null;
}

export type FlowNodeType = "TRIGGER" | "CHOICE" | "NOUL" | "ACTION" | "SUB-FLOW";

export interface DecisionGraph {
  name: string;
  intro: string;
  nodes: { id: string; type: FlowNodeType; name: string; body: string; x: number; y: number; ports: string[] }[];
  wires: { from: string; port: number; to: string }[];
  samples: {
    id: string;
    label: string;
    /** "from:port>to" keys of the wires the sample took. */
    taken: string[];
    reached: Record<string, string>;
    path: string;
    stats: string;
  }[];
}

/** A change to a workflow drafted with the Coordinator: clarify, then diff, tests, activate. */
export interface WorkflowEdit {
  id: string;
  workflow_id: string;
  request: string;
  phase: "clarify" | "review" | "active" | "reverted";
  messages: { actor: Actor; text: string; options?: { id: string; label: string; sub: string }[] }[];
  proposal: {
    classification: "ordinary" | "new_permission";
    banner_title: string;
    banner_text: string;
    from_version: string;
    to_version: string;
    file: string;
    diff: { sign: " " | "+" | "-"; text: string }[];
    tests: { name: string; result: string; pass: boolean }[];
    effect: string;
    /** Non-empty: activation needs an explicit grant. */
    permission_delta: string[];
    grant_label: string | null;
    /** The change can't be undone once it acts (a permanent delete): confirm before granting. */
    irreversible: boolean;
  } | null;
  done: { title: string; text: string } | null;
}

/** Requests the Coordinator offers as one-tap starts in the edit panel. */
export interface EditSuggestions {
  lead: string;
  items: { id: string; label: string; active: boolean }[];
}

// ---------- Team, channels, conversations ----------

export interface Route {
  topic: string;
  persona: PersonaId;
  gets: string;
}

export interface Routed {
  id: string;
  at: string;
  persona: PersonaId;
  topic: string;
  text: string;
  state: string;
  live: boolean;
}

export interface Conversation {
  id: string;
  persona: PersonaId;
  topic: string;
  at: string;
  title: string;
  link_label: string;
  target: { kind: "item"; id: string } | { kind: "workflow"; id: string } | { kind: "ask" };
}

export interface AskMessage {
  id: string;
  actor: Actor;
  at: string;
  text: string;
  /** Live rows read from Work when the message renders, so the answer can't go stale. */
  embed?: "needs_you";
  tail?: string;
}

// ---------- Today ----------

export interface TodaySummary {
  day_title: string;
  needs_count: number;
  team_count: number;
  bad_sources: number;
}

// ---------- Development only ----------

export type Dataset = "demo" | "worst" | "empty";
/** Outside events the mock can inject, since the web app has no simulated Telegram panel. */
export type SimEvent =
  | "receipt_clear"
  | "receipt_ambiguous"
  | "service_recovers"
  | "telegram_answer"
  | "advance_days"
  | "reset";

export interface SimState {
  dataset: Dataset;
  clock_label: string;
  available: Record<SimEvent, boolean>;
  hint: string;
}
