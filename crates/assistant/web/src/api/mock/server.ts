// In-memory implementation of the AssistantApi over the demo scenario. Development and tests
// only: the HTTP API of `crates/assistant` replaces it behind the same interface.

import type { AssistantApi } from "../client";
import type { Dataset, Decision, SimEvent, Source, Surface, WorkItem } from "../types";
import { TIME_ZONE, stamp } from "./clock";
import { worstCase } from "./datasets";
import * as D from "./derive";
import * as S from "./scenario";

class NotFound extends Error {
  constructor(what: string) {
    super(`not found: ${what}`);
  }
}

export function createMockApi(initial?: Partial<{ state: S.State; dataset: Dataset }>): AssistantApi {
  let state: S.State = initial?.state ?? S.initialState();
  let dataset: Dataset = initial?.dataset ?? "demo";
  const listeners = new Set<() => void>();

  const set = (next: S.State) => {
    if (next === state) return;
    state = next;
    listeners.forEach((l) => l());
  };
  // Every read returns a fresh copy: callers can never mutate the scenario.
  const out = <T>(v: T): Promise<T> => {
    const copy = structuredClone(v);
    return Promise.resolve(dataset === "worst" ? worstCase(copy) : copy);
  };
  const isEmpty = () => dataset === "empty";
  const items = () => D.workItems(state);

  const answer = (id: string, optionId: string, via: Surface) => {
    switch (id) {
      case "pay":
        return set(S.markPaid(state, via));
      case "rcpt":
        if (optionId === "after" || optionId === "canteen" || optionId === "neither") set(S.answerReceipt(state, optionId, via));
        return;
      case "repair":
        return set(optionId === "approve" ? S.approve(state, via) : S.decline(state, via));
      case "swim":
        return set(S.signSwim(state, via));
    }
  };
  const decision = (id: string): Decision => {
    const d = D.decisions(state).find((x) => x.id === id);
    if (!d) throw new NotFound(`decision ${id}`);
    return d;
  };

  const api: AssistantApi = {
    features: { ask: true, workflowEdit: true, channels: true },
    clock: () => out({ now: stamp(state.day, state.tick), time_zone: TIME_ZONE }),
    today: () => {
      const sum = D.todaySummary(state, items());
      return out(isEmpty() ? { ...sum, needs_count: 0, team_count: 0, bad_sources: 0 } : sum);
    },

    decisions: () => out(isEmpty() ? [] : D.decisions(state)),
    answerDecision: async (id, optionId) => {
      const d = decision(id);
      // The first valid answer wins; a late one (a stale button, the other surface) changes nothing.
      if (d.state === "open" && d.options.some((o) => o.id === optionId)) answer(id, optionId, "web");
      return out(decision(id));
    },
    undoDecision: async (id) => {
      if (id === "pay") set(S.undoPaid(state));
      return out(decision(id));
    },

    workItems: () => {
      const I = items();
      return out(isEmpty() ? [] : D.ITEM_ORDER.map((k) => I[k]).filter((x): x is WorkItem => !!x));
    },
    workItem: async (id) => {
      const it = items()[id];
      if (!it || isEmpty()) throw new NotFound(`work item ${id}`);
      return out(it);
    },
    itemAction: async (id, actionId) => {
      let message: string | null = null;
      if (id === "inv-nov" && actionId === "mark_paid") set(S.markPaid(state, "web"));
      else if (id === "inv-nov" && actionId === "undo_paid") set(S.undoPaid(state));
      else if (id === "swim" && actionId === "sign") set(S.signSwim(state, "web"));
      else if (id === "bike" && actionId === "dismiss_offer") set(S.hideOffer(state, "web"));
      else if (id === "bike" && actionId === "open_offer") message = "Would open cyclesmartin.example in a new tab (preview data).";
      else if (id === "bike" && actionId === "change_target") message = "Ask Shopper in Telegram › Shopping, or in Ask.";
      else if (id === "bike" && actionId === "stop_watching") message = "Stopping the watch would move it to Done (preview data).";
      return { message };
    },

    suggestions: () => out(isEmpty() ? [] : D.suggestions(state)),
    dismissSuggestion: async (id) => {
      set(S.hideOffer(state, "web"));
      return out(D.suggestions(state).find((x) => x.id === id)!);
    },
    restoreSuggestion: async (id) => {
      set(S.undoOffer(state));
      return out(D.suggestions(state).find((x) => x.id === id)!);
    },

    activities: () => out(isEmpty() ? [] : D.activities(state)),
    sources: () => {
      const list = D.sources(state);
      const now = stamp(state.day, state.tick);
      return out(isEmpty() ? list.map((x): Source => ({ ...x, state: "ok", summary: "nothing new", detail: null, fix: null, checked_at: now, last_ok_at: now })) : list);
    },
    fixSource: async (id) => {
      if (id === "portal") set(S.reconnect(state));
      return out(D.sources(state).find((x) => x.id === id)!);
    },

    // Empty data: every source checks fine, so no workflow is failing.
    workflows: () => out(isEmpty() ? D.workflows(state).map((w) => (w.state === "failing" ? { ...w, state: "active" as const, last_run: "Today · nothing new" } : w)) : D.workflows(state)),
    workflow: async (id) => {
      const w = D.workflows(state).find((x) => x.id === id);
      if (!w) throw new NotFound(`workflow ${id}`);
      return out(w);
    },
    runs: (id) => out(isEmpty() ? [] : D.runs(state, id)),
    decisionGraph: (id) => out(D.decisionGraph(state, id)),
    editSuggestions: (id) => out(D.editSuggestions(state, id)),
    workflowEdit: (id) => out(D.workflowEdit(state, id)),
    startEdit: async (id, request) => {
      const scn: S.EditScenario = request === "earlier" || /earlier|sooner|reminder/i.test(request) ? "earlier" : request === "delete" || /delete|trash|confirmation/i.test(request) ? "delete" : "other";
      const text = request === "earlier" ? "Remind me two days earlier" : request === "delete" ? "Delete confirmation emails after keeping the receipt" : request;
      if (id === "childcare") set(S.startEdit(state, scn, text));
      const e = D.workflowEdit(state, id);
      if (!e) throw new NotFound(`edit for ${id}`);
      return out(e);
    },
    answerEdit: async (editId, optionId) => {
      if (state.edit?.id === editId) set(S.chooseEdit(state, optionId));
      return out(D.workflowEdit(state, "childcare")!);
    },
    activateEdit: async (editId, grant) => {
      if (state.edit?.id === editId) set(S.activate(state, grant));
      return out(D.workflowEdit(state, "childcare")!);
    },
    revertEdit: async (editId) => {
      if (state.edit?.id === editId) set(S.revert(state));
      return out({ ...(D.workflowEdit(state, "childcare") ?? { id: editId, workflow_id: "childcare", request: "", messages: [], proposal: null, done: null }), phase: "reverted" as const });
    },
    discardEdit: async (editId) => {
      if (state.edit?.id === editId) set({ ...state, edit: null });
    },

    personas: () => out(D.personas(state, isEmpty() ? {} : items())),
    routes: () => out(D.ROUTES),
    routed: () => out(isEmpty() ? [] : D.routed(state)),
    conversations: () => out(isEmpty() ? [] : D.conversations(state)),
    askThread: () => out(D.askThread(state, items())),
    ask: async (text) => {
      const t = stamp(state.day, state.tick);
      set({ ...state, tick: state.tick + 1, asks: state.asks.concat({ at: t, text }) });
      return out(D.askThread(state, items()));
    },

    subscribe: (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },

    dev: {
      state: () => {
        const s = state;
        const open = D.decisions(s).filter((d) => d.state === "open" && d.kind !== "your_move");
        return out({
          dataset,
          clock_label: `${s.day >= 4 ? "Fri 4 Dec" : "Tue 1 Dec"} · ${stamp(s.day, s.tick).slice(11, 16)}`,
          available: {
            receipt_clear: !s.receipt, receipt_ambiguous: !s.receipt,
            service_recovers: s.incident === "open" || s.incident === "declined",
            telegram_answer: open.length > 0 || !s.paid,
            advance_days: s.day < 4, reset: true,
          },
          hint: !s.paid && !s.receipt ? "Receipts follow the payment: mark the invoice paid first, here or with “Answer in Telegram”." : "",
        });
      },
      simulate: async (event: SimEvent) => {
        switch (event) {
          case "receipt_clear":
          case "receipt_ambiguous": {
            const next = S.receiptArrives(state, event === "receipt_clear" ? "clear" : "ambiguous");
            if (!next) return { narration: "The receipt follows the payment: mark the invoice paid first." };
            set(next);
            return { narration: event === "receipt_clear" ? "Receipt attached to a done item, without reopening it." : "Budget has one question about a receipt." };
          }
          case "service_recovers": {
            const next = S.recover(state);
            if (!next) return { narration: "photo-sync is not down." };
            set(next);
            return { narration: "Recovered without intervention. The approval request is withdrawn." };
          }
          case "telegram_answer": {
            // The owner answers the latest open question in Telegram: the web must show the
            // answer and where it came from, without a second record.
            const open = D.decisions(state).filter((d) => d.state === "open").sort((a, b) => b.asked_at.localeCompare(a.asked_at));
            const d = open.find((x) => x.kind !== "your_move") ?? open[0];
            if (!d) return { narration: "Nothing is open in Telegram." };
            const opt = d.options[0]!;
            answer(d.id, opt.id, "telegram");
            return { narration: `Answered in Telegram › ${d.also_asked_in?.split("› ")[1] ?? "General"}: ${opt.label}.` };
          }
          case "advance_days":
            set(S.advance(state));
            return { narration: "Now Friday 4 December, 08:05. The offer expired and left Today; the watch continues." };
          case "reset":
            set(S.initialState());
            return { narration: "Back to Tuesday 1 December, 09:20." };
        }
      },
      setDataset: async (d) => {
        dataset = d;
        listeners.forEach((l) => l());
      },
    },
  };
  return api;
}
