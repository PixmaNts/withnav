// Projection of a session's event stream into what the transcript shows.
//
// One pure reducer handles history replay and live events alike: the server
// replays durable events first on every (re)connection, then streams live ones,
// so a reopened conversation and a running one reach the same state. Replay
// carries no `llm.delta` (it is live-only), so `llm.response` is authoritative
// for a step's text and reasoning; deltas only fill it in while it streams.

import { NAV_WORDS, type ChatWords } from "./words";
import type { ContextSnapshot, Envelope, ImageRef } from "../api/types";
import { goalNote, outcomeText, remembered } from "./outcome";
import { tokens } from "../lib/format";

export { tokens };
import { parseWake, type WakeNote } from "./wake";

export type ToolStatus = "running" | "ok" | "error" | "denied" | "interrupted";

export interface AskChoices {
  header?: string;
  options: { label: string; description?: string }[];
  multiple: boolean;
  allow_custom: boolean;
  recommended?: number;
}
export interface AskAnswer { question_call_id: string; selected: number[]; custom?: string }
export type SecretTtl = "1h" | "24h" | "session";
export type SecretScope = "session" | "workspace";
/** What `request_secret` asks for: metadata only, never a value. */
export interface SecretRequest { name: string; label: string; reason: string; defaultTtl: SecretTtl; defaultScope: SecretScope }
/** How the server settled a secret request (`message.received.secret`). */
export interface SecretNote { requestId?: string; name: string; outcome: "stored" | "declined"; scope?: SecretScope; ttl?: SecretTtl; expiresAt?: string }
export type Question = {
  type: "question"; text: string; questionCallId?: string; choices?: AskChoices; answer?: AskAnswer; ignored?: boolean;
  /** Set for a `request_secret`: the card asks for a value instead of an answer. */
  secret?: SecretRequest; secretNote?: SecretNote; agent?: string | null;
  /** The turn that waited on it was cancelled: nav no longer takes an answer. */
  withdrawn?: true;
};

const TTLS: SecretTtl[] = ["1h", "24h", "session"];
const SCOPES: SecretScope[] = ["session", "workspace"];
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const asTtl = (v: any): SecretTtl | undefined => (TTLS.includes(v) ? v : undefined);
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const asScope = (v: any): SecretScope | undefined => (SCOPES.includes(v) ? v : undefined);
// eslint-disable-next-line @typescript-eslint/no-explicit-any
function secretRequest(d: any): SecretRequest | undefined {
  if (typeof d?.name !== "string" || typeof d.label !== "string" || typeof d.reason !== "string") return undefined;
  return { name: d.name, label: d.label, reason: d.reason, defaultTtl: asTtl(d.default_ttl) ?? "24h", defaultScope: asScope(d.default_scope) ?? "session" };
}
// eslint-disable-next-line @typescript-eslint/no-explicit-any
function secretNote(v: any): SecretNote | undefined {
  if (typeof v?.name !== "string" || (v.outcome !== "stored" && v.outcome !== "declined")) return undefined;
  return { name: v.name, outcome: v.outcome, requestId: typeof v.request_id === "string" ? v.request_id : undefined,
    scope: asScope(v.scope), ttl: asTtl(v.ttl), expiresAt: typeof v.expires_at === "string" ? v.expires_at : undefined };
}

export interface ToolCall {
  id: string;
  name: string;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  args: any;
  status: ToolStatus;
  output?: string;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  metadata?: any;
}

export type TurnPart =
  | { type: "reasoning"; stepId: string }
  | { type: "text"; stepId: string; text: string }
  | { type: "tools"; calls: string[] }
  | { type: "permission"; requestId: string }
  | Question;

export interface Turn {
  kind: "turn";
  key: string;
  turnId: string;
  /** The task (Captain message) the turn works on. */
  taskId: string;
  /** The agent in force when the turn started, when the stream said so. */
  agent: string | null;
  parts: TurnPart[];
  reasoning: Record<string, string>;
  status: "running" | "done" | "error" | "interrupted" | "yielded";
  error?: string;
  durationMs?: number;
}

export interface Permission {
  /** What the call will do, in the host's words, when it says. */
  summary?: string;
  alwaysLabel?: string;
  skillName?: string;
  requestId: string;
  toolCallId: string;
  tool: string;
  agent: string;
  reason: string;
  scope: { kind: string; value: string };
  arguments: string;
  childSessionId?: string;
  /** The server keeps this request when it stops, and takes its answer after a restart. */
  kept?: boolean;
  /** `allow_once` | `allow_folder` | `deny` | `cancelled` | `expired`, absent while waiting. */
  resolution?: string;
  /** What a denial told the model, or why an Always answer was not saved. */
  message?: string;
  /** False when an Always answer could not save its rules: the call ran once. */
  alwaysSaved?: false;
  /** The answer is bound to this call and turn: another call under the same id is stale. */
  callDigest?: string;
  turnId?: string;
  /** The parallel metacognition review, when the server runs one for this request. */
  review?: PermissionReview;
  /** Who answered: `captain`, `bypass` or `metacognition`. Absent when the request was cancelled or expired. */
  approvedBy?: string;
  /** The Captain answered while the review was still running: it was stopped, not finished. */
  reviewCancelled?: true;
}

/** `allowed` is the review's own decision, read from `permission.resolved`; the rest come from `permission.review`. */
export interface PermissionReview {
  state: "reviewing" | "wait" | "unavailable" | "held" | "allowed";
  conclusion?: string;
  basis?: string;
  consequence?: string;
}

const REVIEW_STATES = new Set(["reviewing", "wait", "unavailable", "held"]);

/** The short texts a review carries; absent ones stay absent. */
function reviewTexts(source: { conclusion?: unknown; basis?: unknown; consequence?: unknown } | undefined) {
  const out: { conclusion?: string; basis?: string; consequence?: string } = {};
  for (const key of ["conclusion", "basis", "consequence"] as const) {
    const value = source?.[key];
    if (typeof value === "string" && value) out[key] = value;
  }
  return out;
}

export type Item =
  | { kind: "captain"; key: string; text: string; skill?: string; images?: ImageRef[] }
  | { kind: "wake"; key: string; text: string; note: WakeNote }
  | { kind: "beacon"; key: string; text: string }
  | { kind: "subagent-result"; key: string; text: string; source: string; agent?: string; outcome?: string; childId?: string }
  | Turn
  /** A permission asked outside any turn shown here (a stream cut mid-turn). */
  | { kind: "permission"; key: string; requestId: string }
  | { kind: "notice"; key: string; text: string; tone: "info" | "error" }
  /** What `/remember` stored: `version` is the one an undo invalidates. */
  | { kind: "remembered"; key: string; itemId: string; version: number; title: string; scope: string; notice?: string }
  /** What a goal check told the agent: an automatic observation, never a Captain message. */
  | { kind: "goal-note"; key: string; text: string; revision: number; at: string };

export interface Child {
  id: string;
  agent: string;
  goal: string;
  toolCallId: string;
  delivery?: string;
  status: "running" | "done" | "failed" | "stopped" | "doubt";
  reason?: string;
  spawnedAt: string;
  endedAt?: string;
  spawnedBy: string;
}

export type Activity = "idle" | "running" | "stopped";

export interface CallRequest {
  id: string;
  name: string;
  args: unknown;
}

export interface SessionView {
  bypass: boolean;
  bypassSeq: number;
  /** Whether bypass changes are told in the transcript: only where the server has nav's bypass. */
  bypassNotices: boolean;
  /** The mode as the events read so far left it; `bypass` may already hold a newer one, from the summary. */
  bypassRead: boolean;
  items: Item[];
  tools: Record<string, ToolCall>;
  /** The calls the latest model response asked for, with their whole arguments. */
  lastCalls: CallRequest[];
  permissions: Record<string, Permission>;
  children: Record<string, Child>;
  activity: Activity;
  agent: string | null;
  model: string | null;
  variant: string | null;
  context: ContextSnapshot | null;
  lastSeq: number | null;
  currentTurn: string | null;
  /** A turn parked for the owner: out of steps, or held by the watchdog. */
  pause: { kind: "budget" | "watchdog"; token?: { incarnation: string; hold_id: string } } | null;
  /** A compaction under way, or asked for when the running turn ends. */
  compaction: "running" | "deferred" | null;
  /** The event that last refused a skill the server had accepted: its text is given back. */
  skillRefused: number | null;
  /** The workspace from `session.start`. */
  workspace: string | null;
  startedAt: string | null;
  endedAt: string | null;
  /** Goes up whenever what the session panel shows (ledger, goal, memory) may have changed. */
  sessionEpoch: number;
  /** The product's words for the lines the stream adds; nav's when absent. */
  words?: ChatWords["transcript"];
}

export const emptyView = (): SessionView => ({
  bypass: false,
  bypassSeq: -1,
  bypassNotices: true,
  bypassRead: false,
  items: [],
  tools: {},
  lastCalls: [],
  permissions: {},
  children: {},
  activity: "idle",
  agent: null,
  model: null,
  variant: null,
  context: null,
  lastSeq: null,
  currentTurn: null,
  pause: null,
  compaction: null,
  skillRefused: null,
  workspace: null,
  startedAt: null,
  endedAt: null,
  sessionEpoch: 0,
});

const wordsOf = (view: SessionView) => view.words ?? NAV_WORDS.transcript;

const str = (value: unknown, fallback = ""): string => (typeof value === "string" ? value : fallback);

export function authorOf(source: string): "captain" | "navigator" | "subagent" {
  if (source === "captain" || source === "driver" || source.startsWith("captain:") || source.startsWith("user:") && source !== "user:subagent") return "captain";
  if (source === "nav" || source.startsWith("nav:") || source === "navigator" || source.startsWith("navigator:")) return "navigator";
  return "subagent";
}

/** What the server puts where it cut arguments too long to review, keeping their head and their tail. */
export const ELIDED = "\n...[output elided]...\n";

const sortedKeys = (_: string, value: unknown) =>
  value && typeof value === "object" && !Array.isArray(value) ? Object.fromEntries(Object.entries(value).sort(([a], [b]) => (a < b ? -1 : 1))) : value;

/**
 * The arguments of the call asked about, whole when the request shows them cut: the same call of the
 * latest response, whose text has the head and the tail that were kept. Provider call ids are reused,
 * and a subagent's are its own: its own stream holds its responses.
 */
function wholeArguments(shown: string, request: { tool_call_id?: unknown; tool?: unknown; child_session_id?: unknown }, calls: CallRequest[]): string {
  const [head, tail] = shown.split(ELIDED);
  if (tail === undefined || request.child_session_id) return shown;
  const [call, another] = calls.filter((c) => c.id === request.tool_call_id && c.name === request.tool);
  if (!call || another) return shown;
  // The server writes object keys in order.
  const text = JSON.stringify(call.args, sortedKeys);
  return text.startsWith(head!) && text.endsWith(tail) ? text : shown;
}

/** `view` with a context snapshot, from its live event or read back; an older one is ignored. */
export function withContext(view: SessionView, p: Envelope["payload"] | ContextSnapshot): SessionView {
  const read = p as Partial<ContextSnapshot>;
  if (typeof read?.window !== "number" || typeof read.percent !== "number") return view;
  // Revisions only order snapshots of one incarnation; a new one replaces.
  const current = view.context;
  if (current && current.incarnation === read.incarnation && current.revision > read.revision!) return view;
  return { ...view, context: read as ContextSnapshot };
}

/** `view` with an authorisation the server says is settled, though no event has said how. */
export function withExpired(view: SessionView, requestId: string): SessionView {
  const perm = view.permissions[requestId];
  if (!perm || perm.resolution) return view;
  return { ...view, permissions: { ...view.permissions, [requestId]: { ...perm, resolution: "expired" } } };
}

/** Applies one envelope. Returns the same object when nothing changed. */
export function reduce(view: SessionView, envelope: Envelope): SessionView {
  // An event at or before the cursor was already applied (a reconnect overlap).
  if (view.lastSeq !== null && envelope.seq <= view.lastSeq) return view;
  const next: SessionView = { ...view, lastSeq: envelope.seq };
  const p = envelope.payload ?? {};
  switch (envelope.kind) {
    case "session.start":
      next.workspace = str(p.workspace) || next.workspace;
      next.startedAt = envelope.occurred_at;
      next.activity = "idle";
      return next;
    case "session.end":
      if (envelope.seq > next.bypassSeq) {
        next.bypass = false;
        next.bypassSeq = envelope.seq;
      }
      next.activity = "stopped";
      next.endedAt = envelope.occurred_at;
      next.currentTurn = null;
      next.pause = null;
      next.compaction = null;
      next.items = next.items.map((item) => (item.kind === "turn" && item.status === "running" ? { ...item, status: "interrupted" } : item));
      next.permissions = mapRecord(next.permissions, (perm) => (perm.resolution || perm.kept ? perm : { ...perm, resolution: "cancelled" }));
      next.tools = mapRecord(next.tools, (call) => (call.status === "running" ? { ...call, status: "interrupted" } : call));
      return next;
    case "message.received": {
      const source = str(p.source);
      const text = str(p.content);
      const key = `m:${envelope.seq}`;
      const author = authorOf(source);
      if (source === "metacognition" || source === "metacognition:remark") {
        next.items = [...next.items, { kind: "beacon", key, text }];
      } else if (author === "captain") {
        const note = secretNote(p.secret);
        if (note) {
          // The host's answer to a secret request settles its card: no Captain bubble.
          let settled = false;
          next.items = next.items.map((item) => item.kind === "turn" ? {
            ...item, parts: item.parts.map((part) => {
              if (part.type !== "question" || !part.secret || part.questionCallId !== note.requestId) return part;
              settled = true;
              return { ...part, secretNote: note };
            }),
          } : item);
          if (!settled) return notice(next, envelope.seq, note.outcome === "stored" ? `Secret $${note.name} provided for ${note.scope === "workspace" ? "this workspace" : "this session"}.` : `Secret $${note.name} declined.`, "info");
          return next;
        }
        // A written message settles what waits: the agent reads it in place of a secret, or as the
        // answer to a choice.
        next.items = next.items.map((item) => item.kind === "turn" ? { ...item, parts: item.parts.map((part) => {
          if (part.type !== "question" || part.withdrawn) return part;
          if (part.secret && !part.secretNote) return { ...part, secretNote: { name: part.secret.name, outcome: "declined" as const, requestId: part.questionCallId } };
          if (part.choices && !part.answer && !part.ignored && !p.answer) return { ...part, answer: { question_call_id: part.questionCallId!, selected: [] } };
          return part;
        }) } : item);
        if (p.answer?.question_call_id) {
          next.items = next.items.map((item) => item.kind === "turn" ? {
            ...item, parts: item.parts.map((part) => part.type === "question" && part.questionCallId === p.answer.question_call_id ? { ...part, answer: p.answer as AskAnswer } : part),
          } : item);
        }
        const skill = ["captain", "driver"].includes(p.selected_skill?.origin) ? str(p.selected_skill?.name) || undefined : undefined;
        const images = Array.isArray(p.images) ? (p.images as ImageRef[]).filter((i) => typeof i?.attachment_id === "string") : [];
        next.items = [...next.items, { kind: "captain", key, text, skill, ...(images.length ? { images } : {}) }];
      } else if (author === "navigator") next.items = [...next.items, { kind: "wake", key, text, note: parseWake(text) }];
      else next.items = [...next.items, { kind: "subagent-result", key, source, ...subagentResult(text, p) }];
      return next;
    }
    case "turn.start": {
      const turnId = str(p.turn_id, `t:${envelope.seq}`);
      const taskId = str(p.task_id);
      next.currentTurn = turnId;
      next.activity = "running";
      next.pause = null;
      // A turn that yielded for a permission resumes as a new turn of the same
      // task once the Captain answers: it continues the same block.
      const last = next.items[next.items.length - 1];
      if (last?.kind === "turn" && last.status === "yielded" && taskId && last.taskId === taskId) {
        next.items = [...next.items.slice(0, -1), { ...last, turnId, status: "running" }];
        return next;
      }
      next.items = [
        ...next.items,
        { kind: "turn", key: `turn:${turnId}`, turnId, taskId, agent: next.agent, parts: [], reasoning: {}, status: "running" },
      ];
      return next;
    }
    case "llm.delta": {
      const delta = p.delta ?? {};
      const stepId = str(p.step_id);
      if (delta.delta_type === "text") return updateTurn(next, str(p.turn_id), (turn) => appendText(turn, stepId, str(delta.text)));
      if (delta.delta_type === "thinking")
        return updateTurn(next, str(p.turn_id), (turn) =>
          setReasoning(turn, stepId, (turn.reasoning[stepId] ?? "") + str(delta.text)),
        );
      return next;
    }
    case "llm.response": {
      const message = p.message ?? {};
      next.lastCalls = Array.isArray(message.tool_calls) ? message.tool_calls : [];
      const stepId = str(p.step_id);
      return updateTurn(next, str(p.turn_id), (turn) => {
        const out = setText(turn, stepId, str(message.text));
        const thinking = str(message.thinking);
        return thinking ? setReasoning(out, stepId, thinking) : out;
      });
    }
    case "tool.pre_call": {
      const id = str(p.tool_call_id, `c:${envelope.seq}`);
      // Who allowed the call is told here, or with its result.
      const gate = p.permission_gate ? { metadata: { permission_gate: p.permission_gate } } : {};
      next.tools = { ...next.tools, [id]: { id, name: str(p.name, "tool"), args: p.args, status: "running", ...gate } };
      return updateTurn(next, next.currentTurn ?? "", (turn) => {
        const last = turn.parts[turn.parts.length - 1];
        if (last?.type === "tools") {
          if (last.calls.includes(id)) return turn;
          return { ...turn, parts: [...turn.parts.slice(0, -1), { type: "tools", calls: [...last.calls, id] }] };
        }
        return { ...turn, parts: [...turn.parts, { type: "tools", calls: [id] }] };
      });
    }
    case "tool.post_call": {
      const id = str(p.tool_call_id, `c:${envelope.seq}`);
      const existing = next.tools[id] ?? { id, name: str(p.name, "tool"), args: undefined, status: "running" as ToolStatus };
      const status: ToolStatus = p.status === "ok" ? "ok" : p.status === "denied" ? "denied" : p.status === "interrupted" ? "interrupted" : "error";
      next.tools = { ...next.tools, [id]: { ...existing, status, output: str(p.output), metadata: existing.metadata ? { ...existing.metadata, ...p.metadata } : p.metadata } };
      return next;
    }
    case "turn.end": {
      if (next.compaction === "running") next.compaction = null;
      const turnId = str(p.turn_id, next.currentTurn ?? "");
      const outcome = str(p.outcome);
      const status: Turn["status"] =
        outcome === "error" ? "error" : outcome === "interrupted" ? "interrupted" : outcome === "yielded" ? "yielded" : "done";
      const error = p.error ? str(p.error.message, JSON.stringify(p.error)) : undefined;
      next.currentTurn = null;
      next.sessionEpoch += 1;
      // A turn yielded to a waiting permission is not over for the Captain.
      const waiting = status === "yielded" && Object.values(next.permissions).some((perm) => !perm.resolution);
      next.activity = next.activity === "stopped" ? "stopped" : waiting ? "running" : "idle";
      const updated = updateTurn(next, turnId, (turn) => ({ ...turn, status, error, durationMs: typeof p.duration_ms === "number" ? (turn.durationMs ?? 0) + p.duration_ms : turn.durationMs }));
      updated.tools = mapRecord(updated.tools, (call) => (call.status === "running" && status !== "done" && status !== "yielded" ? { ...call, status: "interrupted" } : call));
      return updated;
    }
    case "agent.state":
      if (p.actor_id && p.actor_id !== "agent:main") return next;
      // `yielded` (waiting on the Captain) leaves the activity turn.end set.
      if (p.to === "running") next.activity = "running";
      else if (p.to === "idle") next.activity = next.activity === "stopped" ? "stopped" : "idle";
      // Cancelling a turn that waited on a question says nothing else of the question.
      if (p.reason === "cancelled") {
        next.items = next.items.map((item) => (item.kind === "turn" ? { ...item, parts: item.parts.map((part) => (part.type === "question" && !part.answer ? { ...part, withdrawn: true as const } : part)) } : item));
      }
      return next;
    case "agent.yield": {
      if (p.kind === "budget" || p.kind === "watchdog") {
        const token = p.details?.pause_token;
        next.pause = {
          kind: p.kind,
          token: typeof token?.incarnation === "string" && typeof token?.hold_id === "string" ? { incarnation: token.incarnation, hold_id: token.hold_id } : undefined,
        };
        return notice(
          next,
          envelope.seq,
          p.kind === "budget" ? wordsOf(next).outOfSteps(typeof p.details?.limit === "number" ? p.details.limit : undefined) : wordsOf(next).watchdog(str(p.question, str(p.details?.reason))),
          "info",
        );
      }
      const secret = p.kind === "secret" && p.question_call_id ? secretRequest(p.details) : undefined;
      return updateTurn(next, str(p.turn_id, next.currentTurn ?? ""), (turn) => ({
        ...turn,
        parts: [...turn.parts, { type: "question", text: str(p.question), questionCallId: p.question_call_id, choices: p.choices, ...(secret ? { secret, agent: turn.agent ?? next.agent } : {}) }],
      }));
    }
    case "permission.requested": {
      const requestId = str(p.request_id);
      if (!requestId || next.permissions[requestId]) return next;
      next.permissions = {
        ...next.permissions,
        [requestId]: {
          requestId,
          toolCallId: str(p.tool_call_id),
          tool: str(p.tool, "tool"),
          agent: str(p.agent, "build"),
          reason: str(p.reason),
          scope: { kind: str(p.scope?.kind), value: str(p.scope?.value) },
          arguments: wholeArguments(str(p.arguments), p, next.lastCalls),
          alwaysLabel: typeof p.always_label === "string" ? p.always_label : undefined,
          summary: typeof p.summary === "string" ? p.summary : undefined,
          skillName: typeof p.skill_script?.skill === "string" ? p.skill_script.skill : undefined,
          childSessionId: typeof p.child_session_id === "string" ? p.child_session_id : undefined,
          callDigest: typeof p.call_digest === "string" ? p.call_digest : undefined,
          turnId: typeof p.turn_id === "string" ? p.turn_id : undefined,
          // A subagent's request ends with the server, whatever its copy here says.
          kept: p.resume && !p.child_session_id ? true : undefined,
        },
      };
      // Shown where it happened: inside the running turn, else on its own.
      const running = next.currentTurn;
      if (running && next.items.some((item) => item.kind === "turn" && item.turnId === running))
        return updateTurn(next, running, (turn) => ({ ...turn, parts: [...turn.parts, { type: "permission", requestId }] }));
      next.activity = next.activity === "stopped" ? "stopped" : "running";
      next.items = [...next.items, { kind: "permission", key: `perm:${requestId}`, requestId }];
      return next;
    }
    case "permission.review": {
      const requestId = str(p.request_id);
      const perm = next.permissions[requestId];
      // A late review of a request that already ended changes nothing.
      if (!perm || perm.resolution || !REVIEW_STATES.has(p.state)) return next;
      next.permissions = { ...next.permissions, [requestId]: { ...perm, review: { state: p.state, ...reviewTexts(p) } } };
      return next;
    }
    case "permission.resolved": {
      const requestId = str(p.request_id);
      const perm = next.permissions[requestId];
      if (!perm) return next;
      const approvedBy = typeof p.approved_by === "string" ? p.approved_by : undefined;
      const resolved: Permission = {
        ...perm,
        resolution: str(p.resolution, "expired"),
        message: typeof p.message === "string" ? p.message : typeof p.always_error === "string" ? p.always_error : undefined,
        alwaysSaved: p.always_saved === false ? false : undefined,
        approvedBy,
      };
      if (approvedBy === "metacognition") resolved.review = { state: "allowed", ...reviewTexts(p.review) };
      else if (approvedBy === "captain" && perm.review?.state === "reviewing") resolved.reviewCancelled = true;
      next.permissions = { ...next.permissions, [requestId]: resolved };
      return next;
    }
    case "model.changed": {
      const identity = p.new ?? {};
      if (typeof identity.model === "string") next.model = identity.model;
      if (typeof identity.agent === "string") next.agent = identity.agent;
      next.variant = typeof p.variant === "string" ? p.variant : null;
      if (p.reason === "initial" || p.reason === "resume-refresh") return next;
      const said = wordsOf(next);
      const what = p.reason === "variant" ? said.variant(next.variant) : p.reason === "agent" ? said.agent(String(next.agent), String(next.model)) : said.model(`${next.model}${next.variant ? ` · ${next.variant}` : ""}`);
      return notice(next, envelope.seq, what, "info");
    }
    case "session.bypass": {
      if (typeof p.enabled !== "boolean") return next;
      const wasOn = next.bypassRead;
      next.bypassRead = p.enabled;
      if (envelope.seq > next.bypassSeq) {
        next.bypass = p.enabled;
        next.bypassSeq = envelope.seq;
      }
      // A reopened session is parked on nothing: nav does not restore a pause.
      if (str(p.by) === "system:resume") next.pause = null;
      // A reopened session always starts without bypass: worth a line only when it had it.
      return str(p.by) === "system:resume" && wasOn && next.bypassNotices ? notice(next, envelope.seq, bypassNotice(p.enabled, str(p.by)), "info") : next;
    }
    case "session.agent_changed": {
      // Turns before the first change ran as `previous`: label them now.
      const previous = str(p.previous);
      if (previous) next.items = next.items.map((item) => (item.kind === "turn" && item.agent === null ? { ...item, agent: previous } : item));
      next.agent = str(p.agent, next.agent ?? "");
      return next;
    }
    case "context.updated":
      return withContext(next, p);
    // Live only: said at each pass, ended by its result, `context.compacted` or the end of the turn.
    case "context.compacting":
      next.compaction = next.compaction ?? "running";
      return next;
    case "context.compacted":
      if (next.compaction === "running") next.compaction = null;
      return notice(next, envelope.seq, wordsOf(next).compacted(tokens(p.estimate_before), tokens(p.estimate_after)), "info");
    case "goal.updated":
    case "goal.cleared":
      next.sessionEpoch += 1;
      return next;
    case "command.result": {
      const name = str(p.name);
      if (name === "compact") next.compaction = p.ok !== false && p.data?.applies === "after_turn" ? "deferred" : null;
      if (name === "skill" && p.ok === false) next.skillRefused = envelope.seq;
      // Not commands: a question ignored, and what the watchdog says, as the terminal client shows it.
      if (name === "question") {
        next.items = next.items.map((item) => item.kind === "turn" ? {
          ...item, parts: item.parts.map((part) => part.type === "question" && part.questionCallId === p.data?.ignored ? { ...part, ignored: true } : part),
        } : item);
        return next;
      }
      // Not a command either: the runtime could not save the turn that just ended.
      if (name === "save") return notice(next, envelope.seq, str(p.error), "error");
      if (name === "watchdog") return p.data?.captain_committed || !str(p.data?.message) ? next : notice(next, envelope.seq, str(p.data.message), "info");
      if (p.ok !== false && ["goal_check", "remember", "forget", "memory"].includes(name)) next.sessionEpoch += 1;
      if (p.ok !== false && name === "goal_check") {
        const note = goalNote(p.data);
        if (!note) return next;
        return { ...next, items: [...next.items, { kind: "goal-note", key: `n:${envelope.seq}`, ...note, at: envelope.occurred_at }] };
      }
      const stored = p.ok !== false && name === "remember" ? remembered(p.data) : null;
      if (stored) return { ...next, items: [...next.items, { kind: "remembered", key: `n:${envelope.seq}`, ...stored }] };
      // Selection switches already show up as `model.changed`.
      const text = outcomeText(str(p.name), p.ok !== false, p.data, typeof p.error === "string" ? p.error : undefined);
      if (text === null) return next;
      return notice(next, envelope.seq, `/${str(p.name, "command")} · ${text}`, p.ok === false ? "error" : "info");
    }
    case "subagent.spawned": {
      const id = str(p.child_session_id);
      if (!id) return next;
      next.children = {
        ...next.children,
        [id]: {
          id,
          agent: str(p.agent, "subagent"),
          goal: str(p.goal),
          toolCallId: str(p.tool_call_id),
          delivery: typeof p.delivery === "string" ? p.delivery : undefined,
          status: "running",
          spawnedAt: envelope.occurred_at,
          spawnedBy: next.agent ?? "build",
        },
      };
      return next;
    }
    case "subagent.done": {
      const id = str(p.child_session_id);
      const child = next.children[id];
      const outcome = str(p.outcome);
      const status: Child["status"] = outcome === "done" ? "done" : outcome === "failed" ? "failed" : "stopped";
      next.children = {
        ...next.children,
        [id]: {
          ...(child ?? { id, agent: str(p.agent, "subagent"), goal: "", toolCallId: "", spawnedAt: envelope.occurred_at, spawnedBy: next.agent ?? "build" }),
          status,
          reason: typeof p.reason === "string" ? p.reason : undefined,
          endedAt: envelope.occurred_at,
        },
      };
      return next;
    }
    case "subagent.watchdog": {
      const id = str(p.child_session_id);
      const child = next.children[id];
      if (!child || child.status !== "running" && child.status !== "doubt") return next;
      const verdict = str(p.verdict);
      next.children = { ...next.children, [id]: { ...child, status: verdict === "doubt" ? "doubt" : verdict === "active" ? "running" : child.status } };
      return next;
    }
    default:
      return next;
  }
}

/**
 * A child's result reaches the parent as a message whose content is JSON
 * (`{agent, outcome, reason, result, untrusted_subagent_output}`); older or
 * other senders may send plain text, shown as is.
 */
// eslint-disable-next-line @typescript-eslint/no-explicit-any
function subagentResult(text: string, p: any): { text: string; agent?: string; outcome?: string; childId?: string } {
  const out = { text, agent: typeof p.agent === "string" ? p.agent : undefined, outcome: typeof p.outcome === "string" ? p.outcome : undefined, childId: typeof p.child_session_id === "string" ? p.child_session_id : undefined };
  try {
    const value = JSON.parse(text);
    if (value && typeof value === "object" && typeof value.result === "string")
      return { ...out, text: value.result || (typeof value.reason === "string" ? value.reason : ""), agent: out.agent ?? value.agent, outcome: out.outcome ?? value.outcome };
  } catch {
    /* plain text */
  }
  return out;
}

export function reduceAll(view: SessionView, envelopes: Envelope[]): SessionView {
  return envelopes.reduce(reduce, view);
}

/** The transcript line for a bypass change, in the TUI's words; `by` is the server's origin tag. */
function bypassNotice(enabled: boolean, by: string): string {
  if (by === "system:resume") return "Bypass off: the session was reopened";
  const from = by.startsWith("parent:") ? " (from the parent session)" : by === "user:cli" ? " (nav run --yes)" : "";
  return enabled
    ? `Bypass on${from}: ordinary permission prompts are skipped; protected requests still ask`
    : `Bypass off${from}`;
}

function notice(view: SessionView, seq: number, text: string, tone: "info" | "error"): SessionView {
  return { ...view, items: [...view.items, { kind: "notice", key: `n:${seq}`, text, tone }] };
}

function mapRecord<T>(record: Record<string, T>, f: (value: T) => T): Record<string, T> {
  let changed = false;
  const out: Record<string, T> = {};
  for (const [id, value] of Object.entries(record)) {
    const mapped = f(value);
    if (mapped !== value) changed = true;
    out[id] = mapped;
  }
  return changed ? out : record;
}

/** Reasoning shows before the step's text: its part is placed there once. */
function setReasoning(turn: Turn, stepId: string, text: string): Turn {
  const reasoning = { ...turn.reasoning, [stepId]: text };
  if (turn.parts.some((part) => part.type === "reasoning" && part.stepId === stepId)) return { ...turn, reasoning };
  const at = turn.parts.findIndex((part) => part.type === "text" && part.stepId === stepId);
  const parts = turn.parts.slice();
  parts.splice(at === -1 ? parts.length : at, 0, { type: "reasoning", stepId });
  return { ...turn, reasoning, parts };
}

/** Applies `f` to the turn `turnId`, or to the last turn when the id is unknown. */
function updateTurn(view: SessionView, turnId: string, f: (turn: Turn) => Turn): SessionView {
  let index = -1;
  for (let i = view.items.length - 1; i >= 0; i--) {
    const item = view.items[i]!;
    if (item.kind === "turn" && (item.turnId === turnId || !turnId)) {
      index = i;
      break;
    }
  }
  if (index === -1) {
    // A step whose turn.start was not seen (a stream cut mid-turn): open one.
    if (!turnId) return view;
    const turn: Turn = { kind: "turn", key: `turn:${turnId}`, turnId, taskId: "", agent: view.agent, parts: [], reasoning: {}, status: "running" };
    return { ...view, items: [...view.items, f(turn)] };
  }
  const turn = view.items[index] as Turn;
  const updated = f(turn);
  if (updated === turn) return view;
  const items = view.items.slice();
  items[index] = updated;
  return { ...view, items };
}

function appendText(turn: Turn, stepId: string, text: string): Turn {
  if (!text) return turn;
  const last = turn.parts[turn.parts.length - 1];
  if (last?.type === "text" && last.stepId === stepId)
    return { ...turn, parts: [...turn.parts.slice(0, -1), { ...last, text: last.text + text }] };
  return { ...turn, parts: [...turn.parts, { type: "text", stepId, text }] };
}

/** The step's final text replaces what streamed; a step never seen streaming is appended. */
function setText(turn: Turn, stepId: string, text: string): Turn {
  const index = turn.parts.findIndex((part) => part.type === "text" && part.stepId === stepId);
  if (index === -1) return text ? { ...turn, parts: [...turn.parts, { type: "text", stepId, text }] } : turn;
  const parts = turn.parts.slice();
  if (text) parts[index] = { type: "text", stepId, text };
  else parts.splice(index, 1);
  return { ...turn, parts };
}

/** The permissions still waiting for an answer. */
export function openPermissions(view: SessionView): Permission[] {
  return Object.values(view.permissions).filter((perm) => !perm.resolution);
}

/** The secret request still waiting for the Captain's value, if any. */
export function waitingSecret(view: SessionView): Question | undefined {
  for (const item of view.items) {
    if (item.kind !== "turn") continue;
    for (const part of item.parts) if (part.type === "question" && part.secret && !part.secretNote && !part.withdrawn) return part;
  }
  return undefined;
}
