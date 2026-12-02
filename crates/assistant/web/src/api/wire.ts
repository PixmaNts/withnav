// The JSON the assistant server sends, as documented in crates/assistant/API.md. Kept apart from
// ./types.ts: the server speaks domain records (milliseconds, persona ids, raw statuses) and
// ./http.ts maps them to the shapes the screens read.

export interface WirePersona {
  id: string;
  name: string;
  role: string;
  topic: string;
  may: string[];
  asks_first: string[];
}

export interface WireItem {
  id: string;
  title: string;
  kind: string | null;
  status: string;
  persona_id: string;
  next_actor: string;
  waiting_for: string;
  why: string;
  due_at: number | null;
  facts: unknown;
  workflow_id: string | null;
  created_at: number;
}

export interface WireEvidence {
  id: string;
  item_id: string;
  kind: string;
  label: string;
  reference: string;
  at: number;
}

export interface WireHandoff {
  id: string;
  item_id: string;
  actor: string;
  description: string;
  at: number;
}

export interface WireDecision {
  id: string;
  item_id: string;
  persona_id: string;
  kind: string;
  title: string;
  context: string;
  evidence_refs: string[];
  options: string[];
  status: "pending" | "answered" | "withdrawn";
  answer: string | null;
  answered_via: string | null;
  answered_at: number | null;
  withdrawn_reason: string | null;
  withdrawn_at: number | null;
  closed_at: number | null;
  created_at: number;
}

export interface WireSuggestion {
  id: string;
  item_id: string;
  title: string;
  context: string;
  expires_at: number;
  status: "active" | "hidden" | "expired";
  closed_at: number | null;
  created_at: number;
}

export interface WireActivity {
  id: string;
  item_id: string | null;
  persona_id: string | null;
  description: string;
  routine: boolean;
  at: number;
}

export interface WireWorkflow {
  id: string;
  name: string;
  persona_id: string;
  status: string;
  current_version: number | null;
  problem: string | null;
}

export interface WireWorkflowVersion {
  id: string;
  workflow_id: string;
  version: number;
  definition: unknown;
  definition_text: string | null;
  diff: string;
  test_cases: unknown;
  permission_delta: string[];
  permissions: string[] | null;
  granted: boolean;
  created_at: number;
}

export interface WireRun {
  id: string;
  workflow_id: string;
  version: number;
  status: string;
  path: unknown;
  item_id: string | null;
  created_item_id: string | null;
  changed_item_id: string | null;
  started_at: number;
  finished_at: number | null;
}

export interface WireReminder {
  id: string;
  item_id: string;
  due_at: number;
  status: "pending" | "fired" | "cancelled";
  message: string;
  fired_at: number | null;
}

/** RFC 3339 strings here, not milliseconds. */
export interface WireSourceHealth {
  source: string;
  status: "ok" | "unchecked";
  checked_at: string;
  last_ok_at: string | null;
  error: string | null;
}

export interface WireToday {
  needs_you: WireItem[];
  decisions: WireDecision[];
  team: WireItem[];
  suggestions: WireSuggestion[];
  activities: WireActivity[];
  done_recently: WireItem[];
  health: WireSourceHealth[];
}

export interface WireDetail {
  item: WireItem;
  evidence: WireEvidence[];
  handoffs: WireHandoff[];
  decisions: WireDecision[];
  suggestions: WireSuggestion[];
  reminders: WireReminder[];
}

export interface WireUndo {
  id: string;
  expires_at: number;
}

/** One message of a persona conversation (`GET /v1/ask`, `GET /v1/threads/{persona}`). */
export interface WireMessage {
  id: string;
  thread: string;
  author: "owner" | "persona";
  persona_id: string;
  via: "web" | "telegram";
  text: string;
  reply_to: string | null;
  decision_id: string | null;
  failed: boolean;
  at: number;
}

export interface WireThread {
  thread: string;
  messages: WireMessage[];
  /** Owner message IDs still waiting for an answer. */
  awaiting: string[];
}

/** One frame of `GET /v1/events`. */
export interface WireEvent {
  seq: number;
  kind: string;
  entity_id: string;
  at: number;
  data: unknown;
}
