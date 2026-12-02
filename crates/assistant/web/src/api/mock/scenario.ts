// The demo household of docs/design/Personal Assistant.dc.html as one state and its actions.
// Every entity the API serves is derived from this state on each read (./derive.ts), so one
// answer shows the same way on every screen, whichever surface gave it.

import { type Day, at, stamp } from "./clock";
import type { Actor, IconName, Surface } from "../types";

export type ReceiptKind = "clear" | "ambiguous";
export type ReceiptAnswer = "after" | "canteen" | "neither";
export type IncidentState = "open" | "approved" | "declined" | "recovered";
export type EditScenario = "earlier" | "delete" | "other";

export interface LogEvent {
  at: string;
  actor: Actor;
  icon: IconName;
  text: string;
  routine?: boolean;
  item?: string;
  /** Tags an event an undo removes again. */
  tag?: "paid" | "hide";
}

export interface EditState {
  id: string;
  scn: EditScenario;
  request: string;
  step: 1 | 2 | 3 | 4;
  choice: string | null;
  version: number | null;
  at: string | null;
}

export interface State {
  day: Day;
  tick: number;
  log: LogEvent[];
  paid: boolean;
  paidVia: Surface | null;
  paidAt: string | null;
  receipt: ReceiptKind | null;
  receiptAt: string | null;
  rAns: ReceiptAnswer | null;
  rVia: Surface | null;
  rAt: string | null;
  offer: "active" | "dismissed";
  offerAt: string | null;
  incident: IncidentState;
  /** The repair request was still open when the service recovered: it is withdrawn, not answered. */
  incWithdrawn: boolean;
  incVia: Surface | null;
  incAt: string | null;
  entOk: boolean;
  entAt: string | null;
  swimDone: boolean;
  swimVia: Surface | null;
  swimAt: string | null;
  earlier: boolean;
  earlierScope: "all" | "after";
  earlierAt: string | null;
  earlierMoved: boolean;
  delRule: "trash" | "delete" | null;
  delAt: string | null;
  edit: EditState | null;
  editSeq: number;
  asks: { at: string; text: string }[];
}

export const RLAB: Record<ReceiptAnswer, string> = {
  after: "After-school care · November",
  canteen: "School canteen · November",
  neither: "Neither (filed in Documents only)",
};

export function initialState(): State {
  return {
    day: 1, tick: 0, log: [],
    paid: false, paidVia: null, paidAt: null,
    receipt: null, receiptAt: null, rAns: null, rVia: null, rAt: null,
    offer: "active", offerAt: null,
    incident: "open", incWithdrawn: false, incVia: null, incAt: null,
    entOk: false, entAt: null,
    swimDone: false, swimVia: null, swimAt: null,
    earlier: false, earlierScope: "all", earlierAt: null, earlierMoved: false, delRule: null, delAt: null,
    edit: null, editSeq: 0, asks: [],
  };
}

const P = (id: "coord" | "budget" | "ops" | "shop"): Actor => ({ kind: "persona", id });
const YOU: Actor = { kind: "owner" };
export const MAILBOX: Actor = { kind: "source", label: "Family mailbox" };
export const MONITOR: Actor = { kind: "source", label: "Home services monitor" };

export const BASE_EVENTS: LogEvent[] = [
  { at: at(1, "03:12"), actor: MONITOR, icon: "alert", item: "photo", text: "photo-sync failed two health checks. Incident opened for Ops." },
  { at: at(1, "03:30"), actor: P("ops"), icon: "check", routine: true, text: "Nightly backup check: 3 of 3 snapshots verified." },
  { at: at(1, "07:00"), actor: P("coord"), icon: "question", text: "School portal: couldn’t sign in. Retrying every hour." },
  { at: at(1, "07:30"), actor: P("coord"), icon: "send", routine: true, text: "Morning digest sent to Telegram › General." },
  { at: at(1, "08:00"), actor: P("shop"), icon: "tag", item: "bike", text: "Price check: Kestrel 20 at €229, Cycles Martin. Suggested until Thu." },
  { at: at(1, "08:58"), actor: MAILBOX, icon: "mail", routine: true, text: "Family mailbox checked: nothing new." },
  { at: at(1, "09:14"), actor: P("ops"), icon: "server", item: "photo", text: "Ops asked you to approve a repair, in Telegram › Tech." },
];

/** Applies one action: advances the clock and appends its timeline events. */
function act(s: State, patch: (t: string) => Partial<State>, log: Omit<LogEvent, "at">[] = []): State {
  const t = stamp(s.day, s.tick);
  return { ...s, ...patch(t), tick: s.tick + 1, log: s.log.concat(log.map((l) => ({ at: t, ...l }))) };
}

const via = (v: Surface) => (v === "telegram" ? " in Telegram" : "");

export function markPaid(s: State, v: Surface): State {
  if (s.paid) return s;
  return act(s, (t) => ({ paid: true, paidVia: v, paidAt: t }), [
    { actor: YOU, icon: "check", item: "inv-nov", tag: "paid", text: `You marked after-school care · November paid${via(v)}. Budget cancelled the reminder.` },
  ]);
}

export function undoPaid(s: State): State {
  if (!s.paid || s.receipt) return s;
  return { ...s, paid: false, paidVia: null, paidAt: null, log: s.log.filter((l) => l.tag !== "paid") };
}

/** A receipt follows the payment; returns null when the event can't happen yet. */
export function receiptArrives(s: State, kind: ReceiptKind): State | null {
  if (s.receipt || !s.paid) return null;
  const log = kind === "clear"
    ? { actor: P("budget"), icon: "receipt" as const, item: "inv-nov", text: "Receipt R-1207 arrived. Budget attached it to after-school care · November; the item stays done." }
    : { actor: P("budget"), icon: "question" as const, item: "inv-nov", text: "Receipt R-1207 arrived and matches two payments. Budget asked you once, here and in Telegram › Budget." };
  return act(s, (t) => ({ receipt: kind, receiptAt: t }), [log]);
}

export function answerReceipt(s: State, c: ReceiptAnswer, v: Surface): State {
  if (s.rAns || s.receipt !== "ambiguous") return s;
  return act(s, (t) => ({ rAns: c, rVia: v, rAt: t }), [
    { actor: YOU, icon: "check", item: c === "canteen" ? "canteen-nov" : "inv-nov", text: `You answered ${v === "telegram" ? "in Telegram" : "on the web"}: ${RLAB[c]}. Both surfaces show the same answer.` },
  ]);
}

export function hideOffer(s: State, v: Surface): State {
  if (s.offer !== "active" || s.day >= 4) return s;
  return act(s, (t) => ({ offer: "dismissed", offerAt: t }), [
    { actor: YOU, icon: "x", item: "bike", routine: true, tag: "hide", text: `You hid the Kestrel 20 offer${via(v)}. The watch continues.` },
  ]);
}

export function undoOffer(s: State): State {
  if (s.offer !== "dismissed" || s.day >= 4) return s;
  return { ...s, offer: "active", offerAt: null, log: s.log.filter((l) => l.tag !== "hide") };
}

export function advance(s: State): State {
  if (s.day >= 4) return s;
  const add: LogEvent[] = [];
  if (s.incident === "recovered" || s.incident === "approved") add.push({ at: at(2, "09:41"), actor: P("ops"), icon: "check", item: "photo", text: "photo-sync healthy for 24 h. Ops closed the incident." });
  if (!s.swimDone) add.push({ at: at(3, "17:40"), actor: P("coord"), icon: "doc", item: "swim", text: "Léa’s swimming form is ready for your signature." });
  if (s.offer === "active") add.push({ at: at(3, "23:59"), actor: P("shop"), icon: "clock", item: "bike", routine: true, text: "The Cycles Martin offer ended. The suggestion left Today on its own; the watch continues." });
  add.push({ at: at(4, "03:30"), actor: P("ops"), icon: "check", routine: true, text: "Nightly backup check: 3 of 3 snapshots verified." });
  add.push({ at: at(4, "07:30"), actor: P("coord"), icon: "send", routine: true, text: "Morning digest sent to Telegram › General." });
  add.push({ at: at(4, "08:00"), actor: P("shop"), icon: "tag", item: "bike", routine: true, text: "Price check: best is €279 at Vélo Centre. Nothing under €260." });
  return { ...s, day: 4, tick: 0, log: s.log.concat(add) };
}

export function recover(s: State): State | null {
  if (s.incident !== "open" && s.incident !== "declined") return null;
  const wasOpen = s.incident === "open";
  return act(s, (t) => ({ incident: "recovered", incWithdrawn: wasOpen, incAt: t }), [
    { actor: P("ops"), icon: "check", item: "photo", text: "photo-sync recovered on its own. Ops withdrew the repair request and is watching it." },
  ]);
}

export function approve(s: State, v: Surface): State {
  if (s.incident !== "open") return s;
  return act(s, (t) => ({ incident: "approved", incVia: v, incAt: t }), [
    { actor: P("ops"), icon: "server", item: "photo", text: `You approved the repair${via(v)}. Ops removed the lock and restarted photo-sync; the first sync passed.` },
  ]);
}

export function decline(s: State, v: Surface): State {
  if (s.incident !== "open") return s;
  return act(s, (t) => ({ incident: "declined", incVia: v, incAt: t }), [
    { actor: YOU, icon: "x", item: "photo", text: `You said not now${via(v)}. Ops will ask again at 18:00 if photo-sync hasn’t recovered.` },
  ]);
}

export function reconnect(s: State): State {
  if (s.entOk) return s;
  return act(s, (t) => ({ entOk: true, entAt: t }), [
    { actor: P("coord"), icon: "refresh", text: "School portal reconnected and checked: nothing new since Mon 18:04." },
  ]);
}

export function signSwim(s: State, v: Surface): State {
  if (s.swimDone || s.day < 4) return s;
  return act(s, (t) => ({ swimDone: true, swimVia: v, swimAt: t }), [
    { actor: YOU, icon: "check", item: "swim", text: "You signed Léa’s swimming form. The Coordinator sent it to the club." },
  ]);
}

// ---------- workflow edits through the Coordinator ----------

export function startEdit(s: State, scn: EditScenario, request: string): State {
  if ((scn === "earlier" && s.earlier) || (scn === "delete" && s.delRule)) return s;
  const id = `edit-${s.editSeq + 1}`;
  return { ...s, editSeq: s.editSeq + 1, edit: { id, scn, request, step: 1, choice: null, version: null, at: null } };
}

export function chooseEdit(s: State, choice: string): State {
  if (!s.edit || s.edit.step !== 1 || s.edit.scn === "other") return s;
  return { ...s, edit: { ...s.edit, step: 2, choice } };
}

export const currentVersion = (s: State) => 3 + (s.earlier ? 1 : 0) + (s.delRule ? 1 : 0);

export function activate(s: State, grant: boolean): State {
  const e = s.edit;
  if (!e || e.step !== 2) return s;
  if (e.scn === "delete" && !grant) return s;
  const v = currentVersion(s) + 1;
  const logs: Omit<LogEvent, "at">[] = [{
    actor: P("coord"), icon: "flow",
    text: `Childcare invoices v${v} is active: ${e.scn === "earlier" ? "reminders 4 days before the due date." : `Régie confirmations ${e.choice === "trash" ? "go to Trash" : "are deleted"} once the receipt is saved.`}`,
  }];
  if (e.scn === "earlier" && !s.paid) logs.push({ actor: P("budget"), icon: "bell", item: "inv-nov", text: "Moved the November reminder from Tue 8 Dec to Sun 6 Dec." });
  return act(s, (t) => (e.scn === "earlier"
    ? { earlier: true, earlierScope: e.choice === "after" ? "after" : "all", earlierAt: t, earlierMoved: !s.paid, edit: { ...e, step: 3, version: v, at: t } }
    : { delRule: e.choice === "delete" ? "delete" : "trash", delAt: t, edit: { ...e, step: 3, version: v, at: t } }), logs);
}

export function revert(s: State): State {
  const e = s.edit;
  if (!e || e.step !== 3) return s;
  return act(s, () => (e.scn === "earlier"
    ? { earlier: false, earlierAt: null, earlierMoved: false, edit: { ...e, step: 4 } }
    : { delRule: null, delAt: null, edit: { ...e, step: 4 } }), [
    { actor: YOU, icon: "refresh", text: "You reverted the last change to Childcare invoices." },
  ]);
}
