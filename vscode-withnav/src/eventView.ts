import type { HostToWebview, PermissionCard, PermissionEvidence, PauseToken, ReviewState, ReviewTexts, SecretInfo, SecretNote, SecretRequest, SecretScope, SecretTtl } from "./chatProtocol";

const TTLS: readonly SecretTtl[] = ["1h", "24h", "session"];
const SCOPES: readonly SecretScope[] = ["session", "workspace"];
const ttl = (value: unknown): SecretTtl | undefined => TTLS.includes(value as SecretTtl) ? value as SecretTtl : undefined;
const scope = (value: unknown): SecretScope | undefined => SCOPES.includes(value as SecretScope) ? value as SecretScope : undefined;

/** The `details` of a secret `agent.yield`, when well formed. */
export function secretRequest(details: any): SecretRequest | undefined {
  if (typeof details?.name !== "string" || typeof details.label !== "string" || typeof details.reason !== "string") return undefined;
  return { name: details.name, label: details.label, reason: details.reason,
    defaultTtl: ttl(details.default_ttl) ?? "24h", defaultScope: scope(details.default_scope) ?? "session" };
}

/** The `secret` of a `message.received`, when well formed. */
export function secretNote(value: any): SecretNote | undefined {
  if (typeof value?.name !== "string" || !["stored", "declined"].includes(value.outcome)) return undefined;
  return { name: value.name, outcome: value.outcome,
    ...(typeof value.request_id === "string" ? { requestId: value.request_id } : {}),
    ...(scope(value.scope) ? { scope: scope(value.scope) } : {}),
    ...(ttl(value.ttl) ? { ttl: ttl(value.ttl) } : {}),
    ...(typeof value.expires_at === "string" ? { expiresAt: value.expires_at } : {}) };
}

/** One row of `GET /v1/sessions/{id}/secrets` (or the `secret` of a submit answer). */
export function secretInfo(value: any): SecretInfo | undefined {
  if (typeof value?.name !== "string" || !scope(value.scope) || !ttl(value.ttl)) return undefined;
  return { name: value.name, scope: scope(value.scope)!, ttl: ttl(value.ttl)!,
    ...(typeof value.expires_at === "string" ? { expiresAt: value.expires_at } : {}),
    createdAt: String(value.created_at ?? ""), useCount: Number(value.use_count ?? 0),
    last4: typeof value.last4 === "string" ? value.last4.slice(-4) : "" };
}

/** Network-free projection shared by live SSE and durable replay. */
export interface WireEnvelope { seq: number; kind: string; payload: any }

export function permissionEvidence(value: any): PermissionEvidence | undefined {
  if (!value || typeof value.policy_version !== "number" ||
      !["instinct", "metacognition", "driver", "captain"].includes(value.source)) return undefined;
  const result: PermissionEvidence = { policy_version: value.policy_version, source: value.source };
  if (typeof value.reason === "string") result.reason = value.reason;
  for (const key of ["verdicts", "overrides", "models"] as const) {
    if (value[key] !== undefined) result[key] = value[key];
  }
  if (typeof value.latency_ms === "number") result.latency_ms = value.latency_ms;
  if (typeof value.truncated === "boolean") result.truncated = value.truncated;
  return result;
}

/** Bound file contents by UTF-8 bytes without splitting a character. Commands stay whole. */
export function boundedContent(text: string, limit = 4096): string {
  const encoder = new TextEncoder();
  const total = encoder.encode(text).length;
  if (total <= limit) return text;
  let bytes = 0;
  let shown = "";
  for (const char of text) {
    const size = encoder.encode(char).length;
    if (bytes + size > limit) break;
    bytes += size;
    shown += char;
  }
  return `${shown}\n(${total - bytes} bytes omitted)`;
}

export function permissionCall(tool: string, argumentsText: string): string {
  let args: any;
  try { args = JSON.parse(argumentsText); }
  catch { return `${argumentsText}\n(Arguments shortened by the server; full call unavailable.)`; }
  const field = (key: string): string => typeof args?.[key] === "string" ? args[key] : "(not provided)";
  const extra = (excluded: string[]): string => Object.entries(args ?? {})
    .filter(([key]) => !excluded.includes(key))
    .map(([key, value]) => key === "replace_all" && value === true
      ? "replace_all: true — replace every occurrence" : `${key}: ${JSON.stringify(value)}`).join("\n");
  if (tool === "bash") return field("command");
  if (tool === "write") return `${field("path")}${extra(["path", "content"]) ? `\n${extra(["path", "content"])}` : ""}\n\nContent\n${boundedContent(field("content"))}`;
  if (tool === "edit") return `${field("path")}${extra(["path", "old_string", "new_string"]) ? `\n${extra(["path", "old_string", "new_string"])}` : ""}\n\nOld\n${boundedContent(field("old_string"))}\n\nNew\n${boundedContent(field("new_string"))}`;
  return JSON.stringify(args, null, 2);
}

export function evidenceLabel(evidence: PermissionEvidence, context: "tool" | "permission", resolution?: string): string {
  if ((evidence.source === "driver" || evidence.source === "captain")) return context === "tool" || resolution === "allow_always" || resolution === "allow_once" || resolution === "allow_folder"
    ? "approved · Captain" : "Captain review required";
  return (evidence.source === "instinct") ? "auto · instinct" : "auto · metacognition";
}

/** Select from the latest response only: provider call ids may be reused. */
export class PermissionCallReplay {
  private latest: any[] = [];
  observe(envelope: WireEnvelope): void {
    if (envelope.kind === "llm.response") this.latest = Array.isArray(envelope.payload?.message?.tool_calls)
      ? envelope.payload.message.tool_calls : [];
  }
  argumentsFor(request: any): string | undefined {
    const matches = this.latest.filter(call => call.id === request.tool_call_id);
    if (matches.length !== 1 || matches[0].name !== request.tool) return undefined;
    const args = matches[0].args;
    if (!args || typeof args !== "object" || Array.isArray(args)) return undefined;
    const serialized = JSON.stringify(args);
    const reviewed = String(request.arguments ?? "");
    try {
      if (!jsonEqual(JSON.parse(reviewed), args)) return undefined;
    } catch {
      // Rust bound_output keeps a JSON head and tail around this exact marker.
      // serde_json sorts object keys; preserve that order for the wire comparison.
      const parts = reviewed.split("\n...[output elided]...\n");
      const canonical = JSON.stringify(sortedJson(args));
      if (parts.length !== 2 || !parts[0] || !parts[1] ||
          !canonical.startsWith(parts[0]) || !canonical.endsWith(parts[1])) return undefined;
    }
    return serialized;
  }
}

function sortedJson(value: any): any {
  if (Array.isArray(value)) return value.map(sortedJson);
  if (!value || typeof value !== "object") return value;
  return Object.fromEntries(Object.keys(value).sort().map(key => [key, sortedJson(value[key])]));
}

function jsonEqual(a: any, b: any): boolean {
  if (a === b) return true;
  if (!a || !b || typeof a !== "object" || typeof b !== "object" || Array.isArray(a) !== Array.isArray(b)) return false;
  const keys = Object.keys(a);
  return keys.length === Object.keys(b).length && keys.every(key => Object.hasOwn(b, key) && jsonEqual(a[key], b[key]));
}

function pauseToken(value: any): PauseToken | undefined {
  return typeof value?.incarnation === "string" && typeof value?.hold_id === "string"
    ? { incarnation: value.incarnation, hold_id: value.hold_id } : undefined;
}

export function eventView(envelope: WireEnvelope, currentTurn?: string, calls?: PermissionCallReplay): HostToWebview | undefined {
  const p = envelope.payload ?? {};
  switch (envelope.kind) {
    case "message.received": {
      const source = String(p.source ?? "");
      const author = source === "captain" || source === "driver" || source === "user:http" || source === "user:cli" ? "captain"
        : source === "nav" || source.startsWith("nav:") || source === "navigator" || source.startsWith("navigator:") ? "navigator" : "subagent";
      const selectedSkill = author === "captain" && typeof p.selected_skill?.name === "string"
        ? { name: p.selected_skill.name, origin: String(p.selected_skill.origin ?? "") } : undefined;
      const secret = author === "captain" ? secretNote(p.secret) : undefined;
      return { type: "message", id: String(p.command_id ?? envelope.seq), author, source,
         text: String(p.content ?? ""), selectedSkill, answer: author === "captain" ? p.answer : undefined,
         images: imageRefs(p.images), ...(secret ? { secret } : {}) };
    }
    case "permission.requested": {
      if (typeof p.request_id !== "string") return undefined;
      const tool = String(p.tool ?? "tool");
      const agent = String(p.agent ?? "agent");
      return { type: "permission", card: {
        requestId: p.request_id, callId: String(p.tool_call_id ?? ""), tool, agent,
        childSessionId: typeof p.child_session_id === "string" ? p.child_session_id : undefined,
        scope: { kind: String(p.scope?.kind ?? ""), value: String(p.scope?.value ?? "") },
        reason: String(p.reason ?? ""), call: permissionCall(tool,
          (!p.child_session_id ? calls?.argumentsFor(p) : undefined) ?? String(p.arguments ?? "")),
        arguments: String(p.arguments ?? ""),
        alwaysLabel: typeof p.always_label === "string" ? p.always_label : undefined,
          skillName: typeof p.skill_script?.skill === "string" ? p.skill_script.skill : undefined,
        evidence: permissionEvidence(p.permission_gate),
        ...(typeof p.call_digest === "string" ? { callDigest: p.call_digest } : {}),
        ...(typeof p.turn_id === "string" ? { turnId: p.turn_id } : {}),
      } };
    }
    case "permission.review": {
      if (typeof p.request_id !== "string" || !["reviewing", "wait", "unavailable", "held"].includes(p.state)) return undefined;
      return { type: "permissionReview", requestId: p.request_id, state: p.state, ...reviewTexts(p) };
    }
    case "permission.resolved":
      return typeof p.request_id === "string" ? { type: "permissionState", requestId: p.request_id,
        resolution: String(p.resolution ?? "expired"),
        message: typeof p.message === "string" ? p.message : typeof p.always_error === "string" ? p.always_error : undefined,
        ...(p.always_saved === false ? { alwaysSaved: false as const } : {}),
        ...(typeof p.approved_by === "string" ? { approvedBy: p.approved_by } : {}),
        ...(p.approved_by === "metacognition" ? { review: reviewTexts(p.review) } : {}) } : undefined;
    case "agent.yield": {
      const id = `pause:${envelope.seq}`;
      const token = pauseToken(p.details?.pause_token);
      if (p.kind === "budget") return { type: "pause", id, kind: "budget",
        text: typeof p.details?.limit === "number" ? `Out of steps (limit: ${p.details.limit})` : "Out of steps", token };
      if (p.kind === "watchdog") return { type: "pause", id, kind: "watchdog",
        text: `Paused by the watchdog: ${String(p.question ?? p.details?.reason ?? "")}`, token };
      const secret = p.kind === "secret" && p.question_call_id ? secretRequest(p.details) : undefined;
       return { type: "question", id: String(p.turn_id ?? currentTurn ?? envelope.seq), text: String(p.question ?? ""), ...(p.question_call_id ? { questionCallId: p.question_call_id } : {}), ...(p.choices ? { choices: p.choices } : {}), ...(secret ? { secret } : {}) };
    }
    case "command.result":
      if (p.name === "watchdog" && !p.data?.captain_committed) return { type: "notice", text: String(p.data?.message ?? "Watchdog notice") };
      return undefined;
    default: return undefined;
  }
}

/** Authoritative open controls: webview ids are checked against this conversation's replay. */
export class ConversationControls {
  calls = new PermissionCallReplay();
  readonly permissions = new Map<string, PermissionCard>();
  readonly pauses = new Map<string, Extract<HostToWebview, { type: "pause" }>>();
  envelopeUpdates(envelope: WireEnvelope): HostToWebview[] {
    const p = envelope.payload ?? {};
    this.calls.observe(envelope);
    const results: HostToWebview[] = [];
    for (const [id, pause] of this.pauses) {
      const startedOrEnded = envelope.kind === "session.end" || envelope.kind === "turn.start" || (envelope.kind === "turn.end" && p.outcome !== "yielded");
      const watchdogResolved = envelope.kind === "command.result" && p.name === "watchdog" &&
        typeof p.data?.resolution === "string" && pause.token &&
        pause.token.incarnation === p.data?.pause_token?.incarnation && pause.token.hold_id === p.data?.pause_token?.hold_id;
      if (startedOrEnded || watchdogResolved) results.push({ type: "pauseState", id, state: "resolved", message: watchdogResolved ? p.data.message : "No longer paused" });
    }
    return results;
  }
  apply(message: HostToWebview): void {
    if (message.type === "permission") this.permissions.set(message.card.requestId, message.card);
    if (message.type === "permissionReview") {
      const card = this.permissions.get(message.requestId);
      if (card) this.permissions.set(message.requestId, { ...card, reviewState: message.state });
    }
    if (message.type === "permissionState" && !["pending", "error"].includes(message.resolution)) this.permissions.delete(message.requestId);
    if (message.type === "pause") this.pauses.set(message.id, message);
    if (message.type === "pauseState" && message.state === "resolved") this.pauses.delete(message.id);
  }
  reset(): void { this.permissions.clear(); this.pauses.clear(); this.calls = new PermissionCallReplay(); }
}

/** The short texts of a review; absent or empty ones stay absent. */
export function reviewTexts(source: unknown): ReviewTexts {
  const out: ReviewTexts = {};
  const read = (source ?? {}) as Record<string, unknown>;
  for (const key of ["conclusion", "basis", "consequence"] as const) {
    const value = read[key];
    if (typeof value === "string" && value) out[key] = value;
  }
  return out;
}

/** The lines a review adds to its card, in reading order. */
export function reviewLines(texts: ReviewTexts): string[] {
  return [texts.conclusion, texts.basis && `Relied on: ${texts.basis}`, texts.consequence && `Consequence: ${texts.consequence}`]
    .filter((line): line is string => !!line);
}

/** The line that says where a waiting request's review stands; none once it ended or when there is no review. */
export function reviewStatus(state: ReviewState | undefined): string | undefined {
  switch (state) {
    case "reviewing": return "Metacognition is reviewing…";
    case "wait": return "Waiting for you: Metacognition did not allow this call.";
    case "held": return "Held for you: the review stopped.";
    case "unavailable": return "No review; your call.";
    default: return undefined;
  }
}

/**
 * The review line of a request that just ended. The review is cancelled only when the Captain
 * answered while it was still running; a stopped turn or a restart is no answer.
 */
export function reviewAfterResolution(state: ReviewState | undefined, approvedBy: string | undefined): string | undefined {
  return approvedBy === "captain" && state === "reviewing" ? "Review cancelled: you answered first." : undefined;
}

export function permissionOutcome(resolution: string, message?: string, alwaysSaved?: false, approvedBy?: string): string {
  // The review only ever allows a call once, whatever the resolution word says.
  if (approvedBy === "metacognition" && resolution.startsWith("allow")) return "Allowed once by Metacognition";
  switch (resolution) {
    case "already_started": return "Already started by Metacognition — it ran once.";
    case "allow_always": return alwaysSaved === false ? `Always not saved: ${message ?? "unknown error"}; ran once` : "Allowed always";
    case "allow_once": return "Allowed once";
    case "allow_folder": return "Allowed for this scope";
    case "allow_config_session": return "Allowed WithNav config for this session";
    case "allow_skill_machine": return "Allowed this user skill's script on this machine";
    case "reject": return message ? `Rejected: ${message}` : "Rejected";
    case "deny": return message ? `Denied: ${message}` : "Denied";
    case "expired": return "Expired: the session restarted";
    case "cancelled": return "Cancelled";
    case "stale": return "No longer waiting: this request was answered, cancelled or expired.";
    case "pending": return "Answer sent · waiting for the server";
    case "error": return message ?? "Could not send the answer. Try again.";
    default: return resolution;
  }
}

/** The well-formed image references of an event field; anything else is dropped. */
export function imageRefs(value: unknown): import("./chatProtocol").ImageRef[] | undefined {
  if (!Array.isArray(value)) return undefined;
  const refs = value.filter((i): i is import("./chatProtocol").ImageRef => typeof i?.attachment_id === "string");
  return refs.length ? refs : undefined;
}
