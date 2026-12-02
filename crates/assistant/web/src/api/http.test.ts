import { describe, expect, it, vi } from "vitest";
import { ApiError, CSRF_HEADER, createHttpApi, facts, localClock } from "./http";
import { affectedRoots } from "./queries";
import { fmtDay } from "@/lib/format";
import type { WireDecision, WireItem, WireMessage, WirePersona, WireSourceHealth, WireSuggestion, WireToday } from "./wire";

// A recorded server: the JSON of crates/assistant/API.md for a small household, answered by a
// fake fetch that also keeps every request it saw.

const NOW = Date.UTC(2026, 11, 1, 9, 20);
const H = 3_600_000;

const personas: WirePersona[] = [
  { id: "budget", name: "Budget", role: "Keeps track of bills", topic: "Budget", may: ["Track invoices"], asks_first: ["Pay a bill"] },
  { id: "ops", name: "Ops", role: "Keeps services healthy", topic: "Tech", may: [], asks_first: [] },
  { id: "shopper", name: "Shopper", role: "Watches prices", topic: "Shopping", may: [], asks_first: [] },
];

const item = (over: Partial<WireItem>): WireItem => ({
  id: "x", title: "X", kind: null, status: "open", persona_id: "budget", next_actor: "owner", waiting_for: "", why: "",
  due_at: null, facts: {}, workflow_id: null, created_at: NOW - 24 * H, ...over,
});

const decision = (over: Partial<WireDecision>): WireDecision => ({
  id: "d", item_id: "incident", persona_id: "ops", kind: "approval", title: "Approve the repair?", context: "Ctx",
  evidence_refs: ["diagnostics"], options: ["Approve", "Not now"], status: "pending", answer: null, answered_via: null,
  answered_at: null, withdrawn_reason: null, withdrawn_at: null, closed_at: null, created_at: NOW - 2 * H, ...over,
});

function household() {
  const items: WireItem[] = [
    item({ id: "bill", title: "Pay the school bill", kind: "bill", due_at: NOW + 72 * H, facts: { amount: 82.5, currency: "EUR", payee: "School" }, workflow_id: "bills" }),
    item({ id: "incident", title: "Photo sync", kind: "incident", persona_id: "ops", next_actor: "ops", waiting_for: "Repair approval" }),
    item({ id: "watch", title: "Bike", kind: "watch", status: "watching", persona_id: "shopper", next_actor: "shopper", facts: { target_price: 500, currency: "EUR", checks: [{ price: 475, at: NOW }] } }),
    item({ id: "closed", title: "Swimming", kind: "appointment", status: "done", persona_id: "budget", next_actor: "nobody" }),
  ];
  const decisions: WireDecision[] = [
    decision({ id: "repair" }),
    decision({ id: "old", item_id: "bill", persona_id: "budget", kind: "question", status: "answered", answer: "Review", answered_via: "telegram", answered_at: NOW - H, closed_at: NOW - H }),
    decision({ id: "moot", status: "withdrawn", withdrawn_reason: "Recovered on its own", withdrawn_at: NOW - H, closed_at: NOW - H }),
  ];
  const suggestions: WireSuggestion[] = [
    { id: "offer", item_id: "watch", title: "Bike under target", context: "The watch continues.", expires_at: NOW + 72 * H, status: "active", closed_at: null, created_at: NOW },
  ];
  const health: WireSourceHealth[] = [
    { source: "family-mailbox", status: "unchecked", checked_at: "2026-12-01T09:00:00Z", last_ok_at: "2026-11-30T18:04:00Z", error: "Fixture source unavailable" },
    { source: "fixture", status: "ok", checked_at: "2026-12-01T09:00:00Z", last_ok_at: "2026-12-01T09:00:00Z", error: null },
  ];
  return { items, decisions, suggestions, health };
}

type Reply = { status?: number; body?: unknown };

function server(state = household(), override: (method: string, path: string) => Reply | undefined = () => undefined) {
  const calls: { method: string; path: string; headers: Record<string, string>; body: unknown; credentials?: RequestCredentials }[] = [];
  const ask: WireMessage[] = [
    { id: "m1", thread: "coordinator", author: "owner", persona_id: "coordinator", via: "telegram", text: "Pay the bill", reply_to: null, decision_id: null, failed: false, at: NOW - H },
    { id: "m2", thread: "coordinator", author: "persona", persona_id: "coordinator", via: "telegram", text: "I cannot pay it.", reply_to: "m1", decision_id: "ask-decision-telegram-1", failed: false, at: NOW - H },
  ];
  const route = (method: string, path: string): Reply => {
    const o = override(method, path);
    if (o) return o;
    const today: WireToday = {
      needs_you: state.items.filter((i) => i.next_actor === "owner" && i.status !== "done" && i.status !== "paid"),
      decisions: state.decisions.filter((d) => d.status === "pending"),
      team: [], suggestions: state.suggestions, done_recently: [], health: state.health,
      activities: [{ id: "a1", item_id: "bill", persona_id: "budget", description: "Invoice reviewed", routine: false, at: NOW - H }],
    };
    const m = /^\/v1\/work\/([^/?]+)(\/complete)?$/.exec(path);
    if (method === "GET" && path === "/v1/today") return { body: today };
    if (method === "GET" && path === "/v1/team") return { body: { personas, items: state.items, workflows: [{ id: "bills", name: "Track bills", persona_id: "budget", status: "active", current_version: 1, problem: null }] } };
    if (method === "GET" && (path === "/v1/decisions" || path === "/v1/decisions?window=recent")) return { body: { decisions: state.decisions } };
    if (method === "GET" && (path === "/v1/suggestions" || path === "/v1/suggestions?window=recent")) return { body: { suggestions: state.suggestions } };
    if (method === "GET" && path === "/v1/sources") return { body: { sources: state.health } };
    if (method === "GET" && path.startsWith("/v1/work?")) return { body: { items: state.items, counts: {} } };
    if (method === "GET" && m && !m[2]) {
      const it = state.items.find((i) => i.id === m[1]);
      if (!it) return { status: 404, body: { error: "not_found" } };
      const evidence = it.id === "incident" ? [{ id: "diagnostics", item_id: "incident", kind: "log", label: "Service diagnostics", reference: "fixture:photo-sync", at: NOW - 3 * H }] : [];
      return { body: { item: it, evidence, handoffs: [], decisions: [], suggestions: it.id === "watch" ? state.suggestions : [], reminders: [] } };
    }
    if (method === "POST" && m?.[2]) {
      const it = state.items.find((i) => i.id === m[1])!;
      if (it.status === "done" || it.status === "paid") return { status: 409, body: { error: "stale" } };
      return { body: { id: "undo-1", expires_at: NOW + 10_000 } };
    }
    if (method === "POST" && path === "/v1/undo/undo-1") {
      state.items[0]!.status = "open";
      return { body: { ok: true } };
    }
    const a = /^\/v1\/decisions\/([^/]+)\/answer$/.exec(path);
    if (method === "POST" && a) return { body: state.decisions.find((d) => d.id === a[1]) };
    if (method === "POST" && path === "/v1/pair/exchange") return { status: 204 };
    if (path === "/v1/ask") return { status: method === "POST" ? 202 : 200, body: { thread: "coordinator", messages: ask, awaiting: [] } };
    return { status: 404, body: { error: "not_found" } };
  };
  const fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input);
    const method = init?.method ?? "GET";
    calls.push({ method, path, headers: (init?.headers ?? {}) as Record<string, string>, body: init?.body ? JSON.parse(String(init.body)) : undefined, credentials: init?.credentials });
    const r = route(method, path);
    return new Response(r.status === 204 ? null : JSON.stringify(r.body === undefined ? {} : r.body), { status: r.status ?? 200, headers: { "Content-Type": "application/json" } });
  });
  return { fetch: fetch as unknown as typeof globalThis.fetch, calls, state };
}

const make = (s = server()) => ({ s, api: createHttpApi({ fetch: s.fetch, now: () => NOW }) });

describe("HttpApi reads", () => {
  it("reads actual Telegram channel state and keeps conversations unavailable", async () => {
    const channel = { enabled: true, health: { status: "ok", last_poll_at: 100 }, routes: [{ topic_id: 99, persona_id: "custom" }], history: [{ id: 1, topic_id: 42, persona_id: "custom", recorded_at: null, delivery_state: "sent", decision_status: "answered", answered_via: "web" }] };
    const { api, s } = make(server(household(), (_method, path) => path === "/v1/channels/telegram" ? { body: channel } : undefined));
    expect(await api.telegram!()).toEqual(channel);
    expect(await api.conversations()).toEqual([]);
    expect(s.calls.at(-1)?.path).toBe("/v1/channels/telegram");
    const failed = make(server(household(), (_method, path) => path === "/v1/channels/telegram" ? { status: 500 } : undefined));
    await expect(failed.api.telegram!()).rejects.toBeInstanceOf(ApiError);
  });
  it("maps decision records: status, answer via/at in ISO, withdrawn reason, evidence labels", async () => {
    const { api } = make();
    const ds = await api.decisions();
    const repair = ds.find((d) => d.id === "repair")!;
    expect(repair).toMatchObject({ state: "open", kind: "approval", asker: "ops", answer: null, asked_at: new Date(NOW - 2 * H).toISOString() });
    expect(repair.options.map((o) => [o.id, o.variant])).toEqual([["Approve", "primary"], ["Not now", "default"]]);
    expect(repair.evidence).toEqual([{ icon: "server", text: "Service diagnostics" }]);
    const old = ds.find((d) => d.id === "old")!;
    expect(old.state).toBe("answered");
    expect(old.answer).toEqual({ option_id: "Review", label: "Review", via: "telegram", at: new Date(NOW - H).toISOString() });
    expect(old.outcome?.text).toBe("Answered in Telegram: Review");
    const moot = ds.find((d) => d.id === "moot")!;
    expect(moot.state).toBe("withdrawn");
    expect(moot.withdrawn?.reason).toBe("Recovered on its own");
    expect(moot.withdrawn?.at).toBe(new Date(NOW - H).toISOString());
    expect(moot.closed_at).toBe(new Date(NOW - H).toISOString());
  });

  it("requests recent history from the server and preserves missing withdrawal times", async () => {
    const s = server();
    s.state.decisions.find((d) => d.id === "moot")!.withdrawn_at = null;
    const { api } = make(s);
    const moot = (await api.decisions()).find((d) => d.id === "moot")!;
    expect(moot.withdrawn?.at).toBeNull();
    await api.suggestions();
    expect(s.calls.map((c) => c.path)).toContain("/v1/decisions?window=recent");
    expect(s.calls.map((c) => c.path)).toContain("/v1/suggestions?window=recent");
  });

  it("offers an owner's open item with no question as one your-move card", async () => {
    const { api } = make();
    const moves = (await api.decisions()).filter((d) => d.kind === "your_move");
    expect(moves.map((d) => d.id)).toEqual(["move:bill"]);
    expect(moves[0]!.options).toEqual([{ id: "complete", label: "Mark paid", variant: "primary" }]);
    expect((await api.today()).needs_count).toBe(2);
  });

  it("shows an unchecked source as couldn't check with its last good check, never as empty", async () => {
    const { api } = make();
    const [mailbox, fixture] = await api.sources();
    expect(mailbox).toMatchObject({ id: "family-mailbox", state: "couldnt_check", last_ok_at: "2026-11-30T18:04:00Z" });
    expect(mailbox!.detail).toContain("Fixture source unavailable");
    expect(fixture!.state).toBe("ok");
    expect((await api.today()).bad_sources).toBe(1);
  });

  it("groups work by who moves next and turns milliseconds into ISO times", async () => {
    const { api } = make();
    const items = await api.workItems();
    expect(Object.fromEntries(items.map((i) => [i.id, i.group]))).toEqual({ bill: "you", incident: "team", watch: "watching", closed: "done" });
    const bill = items.find((i) => i.id === "bill")!;
    expect(bill.facts).toContainEqual({ key: "Amount", value: "€82.50" });
    expect(bill.workflow).toEqual({ id: "bills", name: "Track bills" });
    expect(bill.actions.map((a) => a.id)).toEqual(["mark_paid"]);
    const watch = await api.workItem("watch");
    expect(watch.domain_block).toMatchObject({ kind: "watch", target: 500, currency: "€", offers: [{ state: "active" }] });
    expect(Date.parse(watch.updated_at)).not.toBeNaN();
  });

  it("drops nested facts and formats booleans", () => {
    expect(facts({ confirmed: true, checks: [{ price: 1 }], shops: ["A", "B"] }, localClock())).toEqual([
      { key: "Confirmed", value: "Yes" },
      { key: "Shops", value: "A, B" },
    ]);
  });

  it("converts only known two-decimal currencies and keeps legacy amounts in major units", () => {
    const clock = localClock();
    for (const currency of ["AUD", "CAD", "CHF", "DKK", "EUR", "GBP", "NOK", "SEK", "USD"]) {
      const expected = currency === "EUR" ? "€82.50" : currency === "GBP" ? "£82.50" : currency === "USD" ? "$82.50" : `82.50 ${currency}`;
      expect(facts({ amount_minor: 8250, currency }, clock)).toEqual([{ key: "Amount", value: expected }]);
    }
    for (const currency of ["JPY", "KWD", "BHD", "TND", "XYZ"]) {
      expect(facts({ amount_minor: 8250, currency }, clock)).toEqual([{ key: "Amount", value: `8250 minor units ${currency}` }]);
    }
    expect(facts({ amount: 82.5, currency: "EUR" }, clock)).toEqual([{ key: "Amount", value: "€82.50" }]);
  });

  it("uses an invoice's civil due date consistently instead of shifting its UTC instant", async () => {
    const s = server();
    const bill = s.state.items[0]!;
    bill.due_at = Date.UTC(2026, 11, 3, 23);
    bill.facts = { amount_minor: 8250, currency: "EUR", due_at: bill.due_at, due_date: "2026-12-04" };
    const { api } = make(s);
    const listed = (await api.workItems()).find((i) => i.id === "bill")!;
    const detail = await api.workItem("bill");
    const move = (await api.decisions()).find((d) => d.id === "move:bill")!;
    expect(listed.when_label).toBe("Fri 4 Dec");
    expect(listed.status).toBe("Your move · due Fri 4 Dec");
    expect(detail.when_label).toBe("Fri 4 Dec");
    expect(detail.facts).toEqual([{ key: "Amount", value: "€82.50" }, { key: "Due", value: "Fri 4 Dec" }]);
    expect(move.when_label).toBe("due Fri 4 Dec");
  });

  it("falls back to the timestamp for missing or invalid civil dates", async () => {
    const s = server();
    const bill = s.state.items[0]!;
    bill.due_at = Date.UTC(2026, 11, 3, 23);
    const expected = fmtDay(new Date(bill.due_at).toISOString(), localClock());
    const { api } = make(s);
    for (const due_date of [undefined, "2026-02-30"]) {
      bill.facts = { due_date };
      expect((await api.workItem("bill")).when_label).toBe(expected);
      expect((await api.decisions()).find((d) => d.id === "move:bill")!.when_label).toBe(`due ${expected}`);
    }
  });
});

describe("HttpApi commands", () => {
  it("sends writes with the CSRF header and the same-origin cookie, never a token", async () => {
    const { s, api } = make();
    await api.answerDecision("repair", "Approve");
    const post = s.calls.find((c) => c.method === "POST")!;
    expect(post.path).toBe("/v1/decisions/repair/answer");
    expect(post.body).toEqual({ answer: "Approve" });
    expect(post.headers[CSRF_HEADER]).toBe("1");
    expect(post.headers.Authorization).toBeUndefined();
    expect(s.calls.every((c) => c.credentials === "same-origin")).toBe(true);
  });

  it("returns the record unchanged when another surface answered first", async () => {
    const s = server(undefined, (m, p) => (m === "POST" && p === "/v1/decisions/old/answer" ? { status: 409, body: { error: "stale" } } : undefined));
    const { api } = make(s);
    const d = await api.answerDecision("old", "Not now");
    expect(d.answer?.option_id).toBe("Review");
  });

  it("completes a your-move card as paid, keeps it answered and undoable, and undoes with the token", async () => {
    const { s, api } = make();
    await api.answerDecision("move:bill", "complete");
    expect(s.calls.find((c) => c.method === "POST")).toMatchObject({ path: "/v1/work/bill/complete", body: { status: "paid" } });
    s.state.items[0]!.status = "paid";
    const card = (await api.decisions()).find((d) => d.id === "move:bill")!;
    expect(card).toMatchObject({ state: "answered", undoable: true, answer: { via: "web" } });
    expect((await api.undoDecision("move:bill")).state).toBe("open");
    expect(s.calls.filter((c) => c.method === "POST").map((c) => c.path)).toEqual(["/v1/work/bill/complete", "/v1/undo/undo-1"]);
  });

  it("reports a 401 to the session listeners and pairs with the code from a pasted link", async () => {
    const s = server(undefined, (_m, p) => (p === "/v1/today" ? { status: 401, body: { error: "unauthorized" } } : undefined));
    const { api } = make(s);
    const lost = vi.fn();
    api.session!.onUnauthorized(lost);
    await expect(api.today()).rejects.toBeInstanceOf(ApiError);
    expect(lost).toHaveBeenCalled();
    await api.session!.pair("http://100.64.0.1:8711/#pair=abc123");
    expect(s.calls.at(-1)).toMatchObject({ path: "/v1/pair/exchange", body: { code: "abc123" } });
  });

  it("keeps screens whose endpoints don't exist yet on an explicit fallback", async () => {
    const { api } = make();
    expect(api.features).toEqual({ ask: true, workflowEdit: true, channels: true });
    expect(api.dev).toBeUndefined();
  });

  it("sends edit commands against one immutable review id with an explicit grant", async () => {
    const reviewed = { id: "edit id", workflow_id: "bills", phase: "review" };
    const s = server(undefined, (method, path) => {
      if (path === "/v1/workflows/bills/edit") return { body: method === "GET" ? null : reviewed };
      if (path.endsWith("/discard")) return { status: 204 };
      if (path.startsWith("/v1/workflow-edits/")) return { body: reviewed };
    });
    const { api } = make(s);
    expect(await api.workflowEdit("bills")).toBeNull();
    await api.startEdit("bills", "remind-before-4");
    await api.answerEdit(reviewed.id, "new-invoices");
    await api.activateEdit(reviewed.id, true);
    await api.revertEdit(reviewed.id);
    await api.discardEdit(reviewed.id);
    const writes = s.calls.filter((c) => c.method === "POST");
    expect(writes.map((c) => c.path)).toEqual([
      "/v1/workflows/bills/edit", "/v1/workflow-edits/edit%20id/clarify", "/v1/workflow-edits/edit%20id/activate",
      "/v1/workflow-edits/edit%20id/revert", "/v1/workflow-edits/edit%20id/discard",
    ]);
    expect(writes[2]?.body).toEqual({ grant: true });
    expect(writes.every((c) => c.headers[CSRF_HEADER] === "1")).toBe(true);
  });

  it("reads the Coordinator's conversation and sends a message with a client id", async () => {
    const s = server();
    const { api } = make(s);
    const thread = await api.askThread();
    expect(thread.map((m) => m.actor)).toEqual([{ kind: "owner" }, { kind: "persona", id: "coord" }]);
    expect(thread[1]!.tail).toMatch(/Nothing was done/);
    expect(thread[0]!.tail).toBeUndefined();
    await api.ask("What is due?");
    const sent = s.calls.find((c) => c.method === "POST" && c.path === "/v1/ask")!;
    expect(sent.body).toMatchObject({ text: "What is due?" });
    expect((sent.body as { client_id: string }).client_id).toMatch(/^[A-Za-z0-9_-]{1,64}$/);
  });
});

describe("live update routing", () => {
  it("refetches only the queries a change kind touches; an unknown kind refetches everything", () => {
    expect([...affectedRoots(["decision.answered"])!]).toEqual(["today", "decisions", "work-item", "telegram"]);
    expect(affectedRoots(["source.changed"])!.has("sources")).toBe(true);
    expect([...affectedRoots(["message.created"])!]).toEqual(["ask"]);
    expect(affectedRoots(["something.new"])).toBeNull();
    expect(affectedRoots(undefined)).toBeNull();
  });
});
