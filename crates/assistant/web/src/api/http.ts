// AssistantApi over the assistant server's HTTP API (crates/assistant/API.md). The server keeps
// lean domain records; this module reads them and builds the shapes of ./types.ts, so the screens
// stay unchanged. What the server cannot do yet is reported through `features` and answered with
// empty results or `NotAvailable`, never with invented data.

import { fmtDay, fmtTime } from "@/lib/format";
import type { AssistantApi, Features, SessionApi } from "./client";
import { openEventStream } from "./events";
import type {
  Activity, Actor, AskMessage, Clock, Decision, DecisionGraph, DecisionKind, DomainBlock, EditSuggestions, EvidenceRef, IconName, ItemAction, Persona, PersonaId,
  Route, Run, Source, Suggestion, Surface, TodaySummary, WorkGroup, WorkItem, Workflow, WorkflowEdit, WorkflowStep,
} from "./types";
import type {
  WireActivity, WireDecision, WireDetail, WireEvidence, WireItem, WireMessage, WirePersona, WireRun, WireSourceHealth,
  WireSuggestion, WireThread, WireToday, WireUndo, WireWorkflow, WireWorkflowVersion,
} from "./wire";

// ---------- transport ----------

export class ApiError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
  ) {
    super(`assistant API ${status} ${code}`);
  }
}

/** The server has no endpoint for this yet; the screen shows its fallback. */
export class NotAvailable extends Error {
  constructor(what: string) {
    super(`not available on this assistant yet: ${what}`);
  }
}

/** Unsafe requests carry this header: the server refuses cookie-authenticated writes without it. */
export const CSRF_HEADER = "X-Assistant-Request";

type Fetch = typeof fetch;

function transport(fetchFn: Fetch, onUnauthorized: () => void) {
  return async function request<T>(path: string, init?: { method?: string; body?: unknown }): Promise<T> {
    const method = init?.method ?? "GET";
    const headers: Record<string, string> = { Accept: "application/json" };
    if (method !== "GET") headers[CSRF_HEADER] = "1";
    if (init?.body !== undefined) headers["Content-Type"] = "application/json";
    const res = await fetchFn(path, {
      method,
      headers,
      body: init?.body === undefined ? undefined : JSON.stringify(init.body),
      credentials: "same-origin",
      cache: "no-store",
    });
    if (res.status === 401) onUnauthorized();
    if (!res.ok) {
      let code = "http";
      try {
        code = ((await res.json()) as { error?: string }).error ?? code;
      } catch {
        // Axum answers some malformed requests in plain text.
      }
      throw new ApiError(res.status, code);
    }
    if (res.status === 204) return undefined as T;
    return (await res.json()) as T;
  };
}

// ---------- small mappings ----------

const PERSONA_IDS: Record<string, PersonaId> = { coordinator: "coord", coord: "coord", budget: "budget", ops: "ops", shopper: "shop", shop: "shop" };
/** The server's persona ids, mapped onto the four the web app draws; an unknown one shows as the Coordinator. */
export const personaId = (id: string | null | undefined): PersonaId => PERSONA_IDS[id ?? ""] ?? "coord";
const isPersona = (id: string) => id in PERSONA_IDS;

export const iso = (ms: number) => new Date(ms).toISOString();
const closed = (it: WireItem) => it.status === "done" || it.status === "paid";
const cap = (s: string) => (s ? s[0]!.toUpperCase() + s.slice(1) : s);
const human = (key: string) => cap(key.replace(/[_-]+/g, " "));

/** The browser's clock and zone: the owner reads times where they are. */
export function localClock(): Clock {
  return { now: new Date().toISOString(), time_zone: Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC" };
}

/** A timeline entry recorded by the assistant itself, with no persona behind it. */
const SYSTEM: Actor = { kind: "source", label: "Assistant" };

function actor(who: string | null | undefined): Actor {
  if (!who || who === "nobody") return { kind: "nobody" };
  if (who === "owner" || who === "you") return { kind: "owner" };
  if (isPersona(who)) return { kind: "persona", id: personaId(who) };
  return { kind: "outside", label: who };
}

/** A message of the Coordinator's conversation as the Ask screen draws it. */
export function askMessage(m: WireMessage): AskMessage {
  const out: AskMessage = {
    id: m.id,
    actor: m.author === "owner" ? { kind: "owner" } : { kind: "persona", id: personaId(m.persona_id) },
    at: iso(m.at),
    text: m.text,
  };
  if (m.decision_id) out.tail = "Nothing was done: it waits for your decision in Needs you.";
  return out;
}

/** A client id for one sent message, so a retried POST is not a second message. */
const clientId = () => (globalThis.crypto?.randomUUID?.() ?? `${Date.now()}-${Math.random().toString(36).slice(2)}`).replace(/[^A-Za-z0-9_-]/g, "");

const ITEM_ICON: Record<string, IconName> = { bill: "receipt", invoice: "receipt", incident: "server", watch: "tag", appointment: "calendar", form: "doc", renewal: "shield" };
const FACTS_TITLE: Record<string, string> = { bill: "Bill", invoice: "Bill", incident: "Incident", watch: "Watch", appointment: "Appointment", form: "Form" };
const EVIDENCE_ICON: Record<string, IconName> = { pdf: "doc", doc: "doc", file: "doc", log: "server", product: "tag", mail: "mail", receipt: "receipt", message: "message", run: "flow" };
const STEP_KINDS = new Set(["event", "flow", "create", "schedule", "wait", "call", "act", "record", "ask"]);
const CURRENCY: Record<string, string> = { EUR: "€", USD: "$", GBP: "£" };
// Keep in sync with the invoice workflow's TWO_DECIMAL_CURRENCIES.
const TWO_DECIMAL_CURRENCIES = new Set(["AUD", "CAD", "CHF", "DKK", "EUR", "GBP", "NOK", "SEK", "USD"]);

function money(amount: unknown, currency: unknown): string {
  const n = typeof amount === "number" ? amount : Number(amount);
  const c = typeof currency === "string" ? currency : "";
  if (!Number.isFinite(n)) return String(amount);
  const sym = CURRENCY[c];
  return sym ? `${sym}${n.toFixed(2)}` : `${n.toFixed(2)}${c ? ` ${c}` : ""}`;
}

function minorMoney(amount: unknown, currency: unknown): string {
  const c = typeof currency === "string" ? currency : "";
  if (typeof amount === "number" && Number.isSafeInteger(amount) && TWO_DECIMAL_CURRENCIES.has(c)) {
    return money(amount / 100, c);
  }
  return `${String(amount)} minor units${c ? ` ${c}` : ""}`;
}

/** A civil date must not be shifted into the browser's time zone. */
function civilDay(value: unknown): string | null {
  if (typeof value !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(value)) return null;
  const date = new Date(`${value}T00:00:00.000Z`);
  if (Number.isNaN(date.getTime()) || date.toISOString().slice(0, 10) !== value) return null;
  return fmtDay(date.toISOString(), { now: date.toISOString(), time_zone: "UTC" });
}

function dueDay(it: WireItem, clock: Clock): string | null {
  const raw = it.facts as Record<string, unknown> | null;
  const civil = (it.kind === "bill" || it.kind === "invoice") ? civilDay(raw?.due_date) : null;
  return civil ?? (it.due_at != null ? fmtDay(iso(it.due_at), clock) : null);
}

/** Facts are a free JSON object written by the persona: show its plain values, in order. */
export function facts(raw: unknown, clock: Clock): WorkItem["facts"] {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return [];
  const f = raw as Record<string, unknown>;
  const out: WorkItem["facts"] = [];
  const due = civilDay(f.due_date);
  for (const [key, value] of Object.entries(f)) {
    if (key === "currency" || value === null || value === undefined) continue;
    if (key === "due_at" && due) continue;
    if (key === "due_date" && due) out.push({ key: "Due", value: due });
    else if (key === "amount_minor") out.push({ key: "Amount", value: minorMoney(value, f.currency) });
    else if (key === "amount" || key.endsWith("_price")) out.push({ key: human(key), value: money(value, f.currency) });
    else if (key.endsWith("_at") && typeof value === "number") out.push({ key: human(key.slice(0, -3)), value: fmtTime(iso(value), clock) });
    else if (typeof value === "boolean") out.push({ key: human(key), value: value ? "Yes" : "No" });
    else if (typeof value === "string" || typeof value === "number") out.push({ key: human(key), value: String(value) });
    else if (Array.isArray(value) && value.every((v) => typeof v === "string" || typeof v === "number")) out.push({ key: human(key), value: value.join(", ") });
    // Nested records (price checks…) belong to a domain block, not to the fact list.
  }
  return out;
}

// ---------- the snapshot every read starts from ----------

interface Team {
  personas: WirePersona[];
  items: WireItem[];
  workflows: WireWorkflow[];
}

interface Ctx {
  clock: Clock;
  personas: Map<string, WirePersona>;
  workflows: Map<string, WireWorkflow>;
  items: Map<string, WireItem>;
  activities: WireActivity[];
}

const personaName = (c: Ctx, id: string) => c.personas.get(id)?.name ?? cap(id);

// ---------- the API ----------

export interface HttpApiOptions {
  fetch?: Fetch;
  /** Milliseconds now, for undo windows and recent-history cut-offs. */
  now?: () => number;
}

export function createHttpApi(options: HttpApiOptions = {}): AssistantApi {
  const fetchFn: Fetch = options.fetch ?? ((...a) => globalThis.fetch(...a));
  const now = options.now ?? (() => Date.now());
  const unauthorized = new Set<() => void>();
  const notifyUnauthorized = () => unauthorized.forEach((l) => l());
  const request = transport(fetchFn, notifyUnauthorized);

  // Undo tokens live in this tab only: the server issues one per completion or hide, for ten
  // seconds, and never lists them.
  const undo = new Map<string, WireUndo>();
  const liveUndo = (key: string) => {
    const t = undo.get(key);
    if (t && t.expires_at > now()) return t;
    undo.delete(key);
    return null;
  };

  const ctx = async (): Promise<Ctx> => {
    const [team, today] = await Promise.all([request<Team>("/v1/team"), request<WireToday>("/v1/today")]);
    return {
      clock: localClock(),
      personas: new Map(team.personas.map((p) => [p.id, p])),
      workflows: new Map(team.workflows.map((w) => [w.id, w])),
      items: new Map(team.items.map((i) => [i.id, i])),
      activities: today.activities,
    };
  };

  // ----- work items -----

  function groupOf(it: WireItem): WorkGroup {
    if (closed(it)) return "done";
    if (it.next_actor === "owner") return "you";
    if (it.status === "watching" || it.kind === "watch") return "watching";
    return isPersona(it.next_actor) ? "team" : "outside";
  }

  function item(c: Ctx, it: WireItem, d?: WireDetail): WorkItem {
    const group = groupOf(it);
    const persona = personaId(it.persona_id);
    const due = dueDay(it, c.clock);
    const related = c.activities.filter((a) => a.item_id === it.id);
    const updated = Math.max(it.created_at, ...related.map((a) => a.at), ...(d?.handoffs ?? []).map((h) => h.at), ...(d?.evidence ?? []).map((e) => e.at));
    const paid = it.status === "paid";
    let st: Pick<WorkItem, "status" | "tone" | "next" | "next_label" | "short">;
    switch (group) {
      case "done":
        st = { status: paid ? "Done · paid" : "Done", tone: "ok", next: { kind: "nobody" }, next_label: "Nobody — done", short: paid ? "Paid" : "Done" };
        break;
      case "you":
        st = { status: due ? `Your move · due ${due}` : "Your move", tone: "accent", next: { kind: "owner" }, next_label: "You", short: it.waiting_for };
        break;
      case "watching":
        st = { status: "Watching", tone: "neutral", next: actor(it.next_actor), next_label: personaName(c, it.next_actor), short: it.waiting_for };
        break;
      case "team":
        st = { status: `With ${personaName(c, it.next_actor)}`, tone: "neutral", next: actor(it.next_actor), next_label: personaName(c, it.next_actor), short: it.waiting_for };
        break;
      default:
        st = { status: `Waiting on ${it.next_actor}`, tone: "neutral", next: actor(it.next_actor), next_label: it.next_actor, short: it.waiting_for };
    }
    const wf = it.workflow_id ? { id: it.workflow_id, name: c.workflows.get(it.workflow_id)?.name ?? it.workflow_id } : null;
    const evidence: EvidenceRef[] = (d?.evidence ?? []).map((e) => ({
      icon: EVIDENCE_ICON[e.kind] ?? "doc",
      title: e.label,
      sub: `${e.reference} · ${fmtTime(iso(e.at), c.clock)}`,
    }));
    if (wf && d) evidence.push({ icon: "flow", title: wf.name, sub: "The workflow behind this item", link: { kind: "workflow", workflow_id: wf.id, label: "Open the workflow" } });
    const handoffs: WorkItem["handoffs"] = d
      ? [
          ...d.handoffs.map((h) => ({ at: iso(h.at), actor: actor(h.actor), text: h.description, ms: h.at })),
          ...related.map((a) => ({ at: iso(a.at), actor: a.persona_id ? actor(a.persona_id) : SYSTEM, text: a.description, ms: a.at })),
        ]
          .sort((a, b) => a.ms - b.ms)
          .map(({ ms: _ms, ...h }) => h)
      : [];
    const actions: ItemAction[] = [];
    if (group === "you") actions.push({ id: it.kind === "bill" || it.kind === "invoice" ? "mark_paid" : "mark_done", label: it.kind === "bill" || it.kind === "invoice" ? "Mark paid" : "Mark done", variant: "primary" });
    if (group === "done" && liveUndo(`item:${it.id}`)) actions.push({ id: "undo_complete", label: paid ? "Undo “paid”" : "Undo “done”", variant: "ghost" });
    return {
      id: it.id,
      icon: ITEM_ICON[it.kind ?? ""] ?? "list",
      title: it.title,
      domain: c.personas.get(it.persona_id)?.topic ?? personaName(c, it.persona_id),
      persona,
      workflow: wf,
      created_label: `Created ${fmtTime(iso(it.created_at), c.clock)}`,
      group,
      ...st,
      waiting: group === "done" ? "Nothing" : it.waiting_for,
      why: it.why,
      when_label: due ?? (group === "done" ? `Done ${fmtDay(iso(updated), c.clock)}` : ""),
      facts_title: FACTS_TITLE[it.kind ?? ""] ?? "Details",
      facts: facts(it.facts, c.clock),
      domain_block: block(c, it, d),
      evidence,
      handoffs,
      actions,
      updated_at: iso(updated),
    };
  }

  function block(c: Ctx, it: WireItem, d?: WireDetail): DomainBlock | null {
    const f = (it.facts ?? {}) as Record<string, unknown>;
    if (it.kind !== "watch" || typeof f.target_price !== "number") return null;
    const checks = Array.isArray(f.checks) ? (f.checks as { price?: unknown; at?: unknown }[]) : [];
    return {
      kind: "watch",
      target: f.target_price,
      currency: CURRENCY[String(f.currency)] ?? String(f.currency ?? ""),
      history: checks
        .filter((x) => typeof x.price === "number" && typeof x.at === "number")
        .map((x) => ({ label: fmtDay(iso(x.at as number), c.clock), price: x.price as number })),
      offers: (d?.suggestions ?? []).map((s) => {
        const st = suggestionState(s);
        return {
          title: s.title,
          state: st,
          state_label: st === "active" ? `until ${fmtDay(iso(s.expires_at), c.clock)}` : st === "expired" ? "expired" : "hidden by you",
          sub: s.context,
        };
      }),
    };
  }

  const detail = (id: string) => request<WireDetail>(`/v1/work/${encodeURIComponent(id)}`);

  // ----- decisions -----

  const suggestionState = (s: WireSuggestion): Suggestion["state"] =>
    s.status === "hidden" ? "dismissed" : s.status === "expired" || s.expires_at <= now() ? "expired" : "active";

  function decisionKind(kind: string): DecisionKind {
    return kind === "approval" || kind === "your_move" ? kind : "question";
  }

  function decision(c: Ctx, w: WireDecision, evidence: Map<string, WireEvidence>): Decision {
    const two = w.options.length <= 2;
    const via: Surface = w.answered_via === "telegram" ? "telegram" : "web";
    const answered = w.status === "answered" && w.answer !== null;
    return {
      id: w.id,
      kind: decisionKind(w.kind),
      asker: personaId(w.persona_id),
      domain: c.personas.get(w.persona_id)?.topic ?? personaName(c, w.persona_id),
      item_id: w.item_id,
      title: w.title,
      context: w.context,
      evidence: w.evidence_refs.map((ref) => {
        const e = evidence.get(ref);
        return { icon: e ? (EVIDENCE_ICON[e.kind] ?? "doc") : "doc", text: e ? e.label : ref };
      }),
      options: w.options.map((o, i) => ({ id: o, label: o, variant: two ? (i === 0 ? "primary" : "default") : "choice" })),
      also_asked_in: null,
      footer: "One answer counts everywhere this was asked.",
      footer_icon: "info",
      when_label: `asked ${fmtTime(iso(w.created_at), c.clock)}`,
      asked_at: iso(w.created_at),
      state: w.status === "pending" ? "open" : w.status,
      answer: answered ? { option_id: w.answer!, label: w.answer!, via, at: iso(w.answered_at ?? w.created_at) } : null,
      withdrawn: w.status === "withdrawn" ? { reason: w.withdrawn_reason ?? "No longer needed", at: w.withdrawn_at == null ? null : iso(w.withdrawn_at) } : null,
      outcome: answered
        ? { text: `Answered${via === "telegram" ? " in Telegram" : ""}: ${w.answer}`, sub: "Recorded once; every open screen shows the same answer.", tone: "ok" }
        : w.status === "withdrawn"
          ? { text: "Withdrawn", sub: w.withdrawn_reason ?? "No longer needed.", tone: "muted" }
          : null,
      undoable: false,
      closed_at: w.closed_at == null ? null : iso(w.closed_at),
      related_item_ids: [],
    };
  }

  /**
   * An item whose next move is the owner's, with no question asked about it, still needs them:
   * it shows as a "your move" card whose answer completes the item, like the item's own action.
   * It stays on screen, answered and undoable, while this tab holds the completion's undo token.
   */
  function yourMove(c: Ctx, it: WireItem): Decision | null {
    const token = liveUndo(`item:${it.id}`);
    const open = !closed(it) && it.next_actor === "owner";
    if (!open && !token) return null;
    const bill = it.kind === "bill" || it.kind === "invoice";
    const label = bill ? "Mark paid" : "Mark done";
    const at = token ? iso(token.expires_at - 10_000) : null;
    const due = dueDay(it, c.clock);
    return {
      id: `move:${it.id}`,
      kind: "your_move",
      asker: personaId(it.persona_id),
      domain: c.personas.get(it.persona_id)?.topic ?? personaName(c, it.persona_id),
      item_id: it.id,
      title: it.title,
      context: it.why,
      evidence: [],
      options: [{ id: "complete", label, variant: "primary" }],
      also_asked_in: null,
      footer: it.waiting_for,
      footer_icon: "clock",
      when_label: due ? `due ${due}` : "",
      asked_at: iso(it.created_at),
      state: open ? "open" : "answered",
      answer: !open && at ? { option_id: "complete", label, via: "web", at } : null,
      withdrawn: null,
      outcome: !open ? { text: bill ? "Marked paid" : "Marked done", sub: "Pending reminders were cancelled.", tone: "ok" } : null,
      undoable: !open && !!token,
      closed_at: at,
      related_item_ids: [],
    };
  }

  async function evidenceFor(itemIds: string[]): Promise<Map<string, WireEvidence>> {
    const details = await Promise.all([...new Set(itemIds)].map((id) => detail(id).catch(() => null)));
    return new Map(details.flatMap((d) => d?.evidence ?? []).map((e) => [e.id, e]));
  }

  async function allDecisions(): Promise<Decision[]> {
    const [c, { decisions }] = await Promise.all([ctx(), request<{ decisions: WireDecision[] }>("/v1/decisions?window=recent")]);
    const shown = decisions;
    const ev = await evidenceFor(shown.map((d) => d.item_id));
    const asked = new Set(decisions.filter((d) => d.status === "pending").map((d) => d.item_id));
    const moves = [...c.items.values()].filter((it) => !asked.has(it.id)).map((it) => yourMove(c, it)).filter((d): d is Decision => !!d);
    return [...shown.map((d) => decision(c, d, ev)), ...moves];
  }

  async function oneDecision(id: string): Promise<Decision> {
    const d = (await allDecisions()).find((x) => x.id === id);
    if (!d) throw new ApiError(404, "not_found");
    return d;
  }

  async function complete(itemId: string, status: "done" | "paid") {
    const token = await request<WireUndo>(`/v1/work/${encodeURIComponent(itemId)}/complete`, { method: "POST", body: { status } });
    undo.set(`item:${itemId}`, token);
  }

  async function undoKey(key: string) {
    const token = liveUndo(key);
    if (!token) throw new ApiError(409, "undo_expired");
    undo.delete(key);
    await request(`/v1/undo/${encodeURIComponent(token.id)}`, { method: "POST" });
  }

  // ----- suggestions -----

  function suggestion(c: Ctx, s: WireSuggestion): Suggestion {
    const it = c.items.get(s.item_id);
    return {
      id: s.id,
      item_id: s.item_id,
      persona: personaId(it?.persona_id),
      title: s.title,
      context: s.context,
      from_label: it ? `from “${it.title}”` : "from a watch",
      expires_at: iso(s.expires_at),
      expires_label: `until ${fmtDay(iso(s.expires_at), c.clock)}`,
      state: suggestionState(s),
      link: null,
      after_text: "The watch continues.",
    };
  }

  async function allSuggestions(): Promise<Suggestion[]> {
    const [c, { suggestions }] = await Promise.all([ctx(), request<{ suggestions: WireSuggestion[] }>("/v1/suggestions?window=recent")]);
    return suggestions.map((s) => suggestion(c, s));
  }

  // ----- sources -----

  function source(c: Ctx, h: WireSourceHealth): Source {
    const ok = h.status === "ok";
    const last = h.last_ok_at ? fmtTime(h.last_ok_at, c.clock) : null;
    const mailbox = h.source.includes("@");
    return {
      id: h.source,
      label: mailbox ? "Mailbox" : human(h.source),
      address: mailbox ? h.source : null,
      state: ok ? "ok" : "couldnt_check",
      checked_at: h.checked_at,
      last_ok_at: h.last_ok_at,
      summary: ok ? "checked" : last ? `couldn’t check since ${last}` : "couldn’t check yet",
      detail: ok ? null : `${h.error ? `${h.error.replace(/\.$/, "")}. ` : ""}Last successful check ${last ?? "never"}.`,
      fix: null,
    };
  }

  // ----- workflows -----

  function steps(definition: unknown): WorkflowStep[] {
    const raw = (definition as { steps?: unknown } | null)?.steps;
    if (!Array.isArray(raw)) return [];
    return raw.map((s): WorkflowStep => {
      if (typeof s === "string") return { kind: (STEP_KINDS.has(s) ? s : "act") as WorkflowStep["kind"], title: human(s), sub: "" };
      const o = (s ?? {}) as { kind?: string; title?: string; sub?: string };
      return { kind: (STEP_KINDS.has(o.kind ?? "") ? o.kind : "act") as WorkflowStep["kind"], title: o.title ?? human(o.kind ?? "step"), sub: o.sub ?? "" };
    });
  }

  function run(c: Ctx, r: WireRun): Run {
    const status: Run["status"] = r.status === "completed" || r.status === "waiting" || r.status === "failed" || r.status === "passed" ? r.status : r.finished_at ? "completed" : "waiting";
    return {
      id: r.id,
      when_label: fmtTime(iso(r.started_at), c.clock),
      title: `Version ${r.version}`,
      path: Array.isArray(r.path) ? r.path.map(String).join(" › ") : JSON.stringify(r.path),
      status,
      item_id: r.item_id ?? r.created_item_id ?? r.changed_item_id,
    };
  }

  type Studio = { trigger: string; allowed: string[]; never: string[]; steps: WorkflowStep[]; has_graph: boolean };

  function workflow(c: Ctx, w: WireWorkflow, versions: WireWorkflowVersion[], runs: WireRun[], studio?: Studio | null): Workflow {
    const current = versions.find((v) => v.version === w.current_version) ?? null;
    const def = (current?.definition ?? null) as { trigger?: unknown } | null;
    const state: Workflow["state"] = w.status === "draft" || w.status === "paused" || w.status === "failing" ? w.status : w.problem ? "failing" : "active";
    const last = [...runs].sort((a, b) => b.started_at - a.started_at)[0];
    return {
      id: w.id,
      name: w.name,
      persona: personaId(w.persona_id),
      state,
      version: w.current_version ? `v${w.current_version}` : "draft",
      trigger: studio?.trigger ?? (typeof def?.trigger === "string" ? cap(def.trigger) : "No trigger yet"),
      last_run: last ? `${fmtTime(iso(last.started_at), c.clock)} · ${last.status}` : w.problem ? w.problem : "Not run yet",
      file: `workflows/${w.id}.toml`,
      permissions: {
        may: studio ? studio.allowed.map((text) => ({ text })) : [...(current?.permissions ?? []).map((text) => ({ text })), ...(current && !current.granted ? current.permission_delta.map((text) => ({ text, new: true })) : [])],
        never: studio?.never ?? [],
      },
      steps: studio?.steps ?? steps(current?.definition),
      has_graph: studio?.has_graph ?? false,
      no_graph_text: studio?.has_graph ? null : "This workflow has no decision flow yet.",
    };
  }

  const workflowDetail = (id: string) =>
    request<{ workflow: WireWorkflow; versions: WireWorkflowVersion[]; runs: WireRun[]; studio?: Studio | null }>(`/v1/workflows/${encodeURIComponent(id)}`);

  const editPath = (id: string) => `/v1/workflows/${encodeURIComponent(id)}/edit`;
  const editCommand = (id: string, action: string) => `/v1/workflow-edits/${encodeURIComponent(id)}/${action}`;

  // ----- live updates -----

  type Listener = (kinds?: string[]) => void;
  const listeners = new Set<Listener>();
  let stream: { stop(): void } | null = null;

  const session: SessionApi = {
    async check() {
      try {
        await request("/v1/session");
        return "paired";
      } catch (e) {
        if (e instanceof ApiError && e.status === 401) return "unpaired";
        throw e;
      }
    },
    async pair(code: string) {
      // The pairing link carries the code in its fragment; accept the whole link pasted too.
      const clean = code.trim().replace(/^.*#pair=/, "");
      await request("/v1/pair/exchange", { method: "POST", body: { code: clean } });
      if (listeners.size && !stream) startStream();
    },
    async logout() {
      stream?.stop();
      stream = null;
      await request("/v1/logout", { method: "POST" });
      notifyUnauthorized();
    },
    onUnauthorized(listener) {
      unauthorized.add(listener);
      return () => unauthorized.delete(listener);
    },
  };

  function startStream() {
    stream = openEventStream({
      fetch: fetchFn,
      onChanges: (kinds) => listeners.forEach((l) => l(kinds)),
      onUnauthorized: () => {
        stream = null;
        notifyUnauthorized();
      },
    });
  }

  const features: Features = { ask: true, workflowEdit: true, channels: true };

  const api: AssistantApi = {
    features,
    session,
    clock: async () => localClock(),
    today: async (): Promise<TodaySummary> => {
      const [c, decisions, today] = await Promise.all([ctx(), allDecisions(), request<WireToday>("/v1/today")]);
      const items = [...c.items.values()];
      const team = items.filter((it) => ["team", "outside", "watching"].includes(groupOf(it))).length;
      const day = new Intl.DateTimeFormat("en-GB", { weekday: "long", day: "numeric", month: "long", timeZone: c.clock.time_zone }).format(new Date());
      return {
        day_title: day.replace(",", ""),
        needs_count: decisions.filter((d) => d.state === "open").length,
        team_count: team,
        bad_sources: today.health.filter((h) => h.status !== "ok").length,
      };
    },

    decisions: allDecisions,
    answerDecision: async (id, optionId) => {
      if (id.startsWith("move:")) {
        const itemId = id.slice(5);
        const c = await ctx();
        const it = c.items.get(itemId);
        if (!it) throw new ApiError(404, "not_found");
        try {
          await complete(itemId, it.kind === "bill" || it.kind === "invoice" ? "paid" : "done");
        } catch (e) {
          // Completed from another surface first: show the record as it now stands.
          if (!(e instanceof ApiError && e.code === "stale")) throw e;
        }
        return (await allDecisions()).find((d) => d.id === id) ?? (await oneDecisionFallback(itemId));
      }
      try {
        await request(`/v1/decisions/${encodeURIComponent(id)}/answer`, { method: "POST", body: { answer: optionId } });
      } catch (e) {
        // The first valid answer wins everywhere; a later one returns the record unchanged.
        if (!(e instanceof ApiError && e.code === "stale")) throw e;
      }
      return oneDecision(id);
    },
    undoDecision: async (id) => {
      if (!id.startsWith("move:")) throw new NotAvailable("taking back an answer");
      await undoKey(`item:${id.slice(5)}`);
      return oneDecision(id);
    },

    workItems: async () => {
      const [c, { items }] = await Promise.all([ctx(), request<{ items: WireItem[] }>("/v1/work?status=all")]);
      return items.map((it) => item(c, it));
    },
    workItem: async (id) => {
      const [c, d] = await Promise.all([ctx(), detail(id)]);
      return item(c, d.item, d);
    },
    itemAction: async (id, actionId) => {
      try {
        if (actionId === "mark_paid") await complete(id, "paid");
        else if (actionId === "mark_done") await complete(id, "done");
        else if (actionId === "undo_complete") await undoKey(`item:${id}`);
        else return { message: "This action isn’t available on this assistant yet." };
      } catch (e) {
        if (e instanceof ApiError && e.code === "stale") return { message: "Already closed elsewhere." };
        if (e instanceof ApiError && e.code === "undo_expired") return { message: "Too late to undo: the item stays done." };
        throw e;
      }
      return { message: null };
    },

    suggestions: allSuggestions,
    dismissSuggestion: async (id) => {
      const token = await request<WireUndo>(`/v1/suggestions/${encodeURIComponent(id)}/hide`, { method: "POST" });
      undo.set(`suggestion:${id}`, token);
      return oneSuggestion(id);
    },
    restoreSuggestion: async (id) => {
      await undoKey(`suggestion:${id}`);
      return oneSuggestion(id);
    },

    activities: async (): Promise<Activity[]> => {
      const c = await ctx();
      return c.activities.map((a) => ({
        id: a.id,
        at: iso(a.at),
        actor: a.persona_id ? actor(a.persona_id) : SYSTEM,
        icon: a.routine || /complet|paid|done|passed/i.test(a.description) ? "check" : /receipt/i.test(a.description) ? "receipt" : "info",
        text: a.description,
        routine: a.routine,
        item_id: a.item_id,
      }));
    },
    sources: async () => {
      const [c, { sources }] = await Promise.all([ctx(), request<{ sources: WireSourceHealth[] }>("/v1/sources")]);
      return sources.map((h) => source(c, h));
    },
    fixSource: async () => {
      throw new NotAvailable("repairing a source");
    },

    workflows: async () => {
      const [c, { workflows }] = await Promise.all([ctx(), request<{ workflows: WireWorkflow[] }>("/v1/workflows")]);
      const details = await Promise.all(workflows.map((w) => workflowDetail(w.id)));
      return details.map((d) => workflow(c, d.workflow, d.versions, d.runs, d.studio));
    },
    workflow: async (id) => {
      const [c, d] = await Promise.all([ctx(), workflowDetail(id)]);
      return workflow(c, d.workflow, d.versions, d.runs, d.studio);
    },
    runs: async (id) => {
      const [c, d] = await Promise.all([ctx(), workflowDetail(id)]);
      return [...d.runs].sort((a, b) => b.started_at - a.started_at).map((r) => run(c, r));
    },
    decisionGraph: (id) => request<DecisionGraph | null>(`/v1/workflows/${encodeURIComponent(id)}/graph`),
    editSuggestions: (id) => request<EditSuggestions>(`${editPath(id)}-suggestions`),
    workflowEdit: (id) => request<WorkflowEdit | null>(editPath(id)),
    startEdit: (id, text) => request<WorkflowEdit>(editPath(id), { method: "POST", body: { request: text } }),
    answerEdit: (id, optionId) => request<WorkflowEdit>(editCommand(id, "clarify"), { method: "POST", body: { option_id: optionId } }),
    activateEdit: (id, grant) => request<WorkflowEdit>(editCommand(id, "activate"), { method: "POST", body: { grant } }),
    revertEdit: (id) => request<WorkflowEdit>(editCommand(id, "revert"), { method: "POST" }),
    discardEdit: (id) => request<void>(editCommand(id, "discard"), { method: "POST" }),

    personas: async (): Promise<Persona[]> => {
      const c = await ctx();
      const items = [...c.items.values()];
      const wfs = [...c.workflows.values()];
      return [...c.personas.values()].map((p) => ({
        id: (isPersona(p.id) ? personaId(p.id) : p.id) as PersonaId,
        name: p.name,
        topic: p.topic,
        role: p.role,
        without_asking: p.may,
        asks_first: p.asks_first,
        workflows: wfs.filter((w) => w.persona_id === p.id).map((w) => w.name),
        open_items: items.filter((it) => it.persona_id === p.id && !closed(it)).length,
      }));
    },
    routes: async (): Promise<Route[]> => {
      const c = await ctx();
      return [...c.personas.values()].map((p) => ({ topic: p.topic, persona: personaId(p.id), gets: p.role }));
    },
    routed: async () => [],
    conversations: async () => [],
    telegram: async () => request("/v1/channels/telegram"),
    askThread: async () => (await request<WireThread>("/v1/ask")).messages.map(askMessage),
    ask: async (text) =>
      (await request<WireThread>("/v1/ask", { method: "POST", body: { text, client_id: clientId() } })).messages.map(askMessage),

    subscribe: (listener) => {
      listeners.add(listener);
      if (!stream) startStream();
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) {
          stream?.stop();
          stream = null;
        }
      };
    },
  };

  async function oneSuggestion(id: string): Promise<Suggestion> {
    const c = await ctx();
    const { suggestions } = await request<{ suggestions: WireSuggestion[] }>("/v1/suggestions");
    const s = suggestions.find((x) => x.id === id);
    if (!s) throw new ApiError(404, "not_found");
    return suggestion(c, s);
  }

  /** A your-move card whose undo window passed: the item, now closed, answered without undo. */
  async function oneDecisionFallback(itemId: string): Promise<Decision> {
    const c = await ctx();
    const it = c.items.get(itemId);
    if (!it) throw new ApiError(404, "not_found");
    const bill = it.kind === "bill" || it.kind === "invoice";
    const label = bill ? "Mark paid" : "Mark done";
    return {
      ...(yourMove(c, { ...it, status: "open", next_actor: "owner" }) as Decision),
      state: "answered",
      answer: { option_id: "complete", label, via: "web", at: new Date(now()).toISOString() },
      outcome: { text: bill ? "Marked paid" : "Marked done", sub: "Closed.", tone: "ok" },
      undoable: false,
    };
  }

  return api;
}
