// Entities derived from the scenario state, in the shapes of ../types.ts. A port of the
// prototype's derived model (docs/design/Personal Assistant.dc.html), split per entity.

import type {
  Activity, Actor, AskMessage, Conversation, Decision, DecisionGraph, EditSuggestions, Persona, PersonaId,
  Route, Routed, Run, Source, Suggestion, TodaySummary, WorkItem, Workflow, WorkflowEdit, WorkflowStep,
} from "../types";
import { at, dayShort, hm, stamp } from "./clock";
import { BASE_EVENTS, MAILBOX, MONITOR, RLAB, type State, currentVersion } from "./scenario";

const P = (id: PersonaId): Actor => ({ kind: "persona", id });
const YOU: Actor = { kind: "owner" };
const NOBODY: Actor = { kind: "nobody" };
const ASSURMUT: Actor = { kind: "outside", label: "Assurmut" };
const surf = (v: string | null) => (v === "telegram" ? "in Telegram" : "on the web");

export const now = (s: State) => stamp(s.day, s.tick);
const today = (s: State) => (s.day >= 4 ? "Fri" : "Today");

// ---------- work items ----------

export function workItems(s: State): Record<string, WorkItem> {
  const I: Record<string, WorkItem> = {};
  const rem = s.earlier ? "Sun 6 Dec" : "Tue 8 Dec";
  const amb = s.receipt === "ambiguous";
  const childcare = { id: "childcare", name: "Childcare invoices" };
  const paidDay = s.paidAt ? dayShort(s.paidAt) : "";

  // Budget: the November after-school invoice, a long-running obligation.
  {
    let rec = "None yet";
    let recState: "none" | "att" | "q" = "none";
    if (s.receipt === "clear" && s.receiptAt) { rec = `R-1207 · attached ${hm(s.receiptAt)}`; recState = "att"; }
    if (amb && !s.rAns) { rec = "R-1207 may be this one · waiting for your answer"; recState = "q"; }
    if (amb && s.rAns === "after") { rec = "R-1207 · attached after your answer"; recState = "att"; }
    if (amb && s.rAns && s.rAns !== "after") rec = `None yet (R-1207 went ${s.rAns === "canteen" ? "to the canteen bill" : "to Documents only"})`;
    const base = { id: "inv-nov", icon: "receipt" as const, title: "After-school care · November", domain: "Budget", persona: "budget" as const, workflow: childcare, created_label: "Created Fri 28 Nov from an invoice mail" };
    let st: Pick<WorkItem, "group" | "status" | "tone" | "next" | "next_label" | "waiting" | "why" | "when_label" | "short">;
    if (!s.paid) st = { group: "you", status: "Your move · due Thu 10 Dec", tone: "accent", next: YOU, next_label: "You", waiting: "Your payment of €148.60, by Thu 10 Dec", why: "You pay school bills yourself. Budget reads them and reminds you; it never pays.", when_label: "Thu 10 Dec", short: "Pay €148.60 by Thu 10 Dec" };
    else if (recState === "q") st = { group: "done", status: "Done · 1 question", tone: "accent", next: YOU, next_label: "You (one question)", waiting: "Which payment receipt R-1207 belongs to", why: "Two November payments match €148.60 and the receipt has no invoice number. The item stays done whatever you answer.", when_label: `Paid ${paidDay}`, short: "Receipt question" };
    else st = { group: "done", status: recState === "att" ? "Done · receipt filed" : "Done · paid", tone: "ok", next: NOBODY, next_label: "Nobody — done", waiting: recState === "att" ? "Nothing" : "Nothing. If a receipt comes, it attaches here.", why: recState === "att" ? `Paid ${paidDay} and the receipt is filed.` : `Paid ${paidDay}. The reminder was cancelled; a late receipt won’t reopen this item.`, when_label: `Paid ${paidDay}`, short: "Paid" };
    const evidence: WorkItem["evidence"] = [
      { icon: "mail", title: "Invoice mail · Fri 28 Nov, 18:21", sub: "“Facture accueil périscolaire — novembre 2026” · Family mailbox" },
      { icon: "doc", title: "facture-FAC-2611-0412.pdf", sub: "Amount and due date read by classify-mail" },
    ];
    if (recState !== "none") evidence.push({ icon: "receipt", title: "recu-R-1207.pdf", sub: recState === "att" ? "Receipt · €148.60 · “Règlement reçu le 01/12/2026”" : "Candidate receipt · €148.60 · no invoice number" });
    evidence.push({ icon: "flow", title: "Run #41 · Childcare invoices", sub: "The execution that created this item", link: { kind: "run", workflow_id: "childcare", label: "Open the run" } });
    const h: WorkItem["handoffs"] = [
      { at: "2026-11-28T18:21:00+01:00", actor: MAILBOX, text: "Invoice mail arrived from the Régie périscolaire." },
      { at: "2026-11-28T18:22:00+01:00", actor: P("budget"), text: "Recognised an after-school invoice and created this item. Next move: you." },
      { at: "2026-11-28T18:23:00+01:00", actor: P("budget"), text: "Scheduled a reminder for Tue 8 Dec, 18:00, in Telegram › Budget." },
    ];
    if (s.earlier && s.earlierMoved) h.push({ at: s.earlierAt, actor: P("coord"), text: "Workflow v4 moved the reminder to Sun 6 Dec, 18:00." });
    if (s.paid) h.push({ at: s.paidAt, actor: YOU, text: `Marked it paid ${surf(s.paidVia)}. Budget cancelled the reminder. Item done.` });
    if (s.receipt) h.push({ at: s.receiptAt, actor: MAILBOX, text: "Receipt R-1207 arrived." });
    if (s.receipt === "clear") h.push({ at: s.receiptAt, actor: P("budget"), text: "Attached it here. The item stays done." });
    if (amb) h.push({ at: s.receiptAt, actor: P("budget"), text: "Two payments match. Asked you once, here and in Telegram › Budget." });
    if (amb && s.rAns) h.push({ at: s.rAt, actor: YOU, text: `Answered ${surf(s.rVia)}: ${RLAB[s.rAns]}.${s.rAns === "after" ? " Attached here." : ""}` });
    I[base.id] = {
      ...base, ...st,
      facts_title: "Bill",
      facts: [
        { key: "Amount", value: "€148.60" }, { key: "Payee", value: "Régie périscolaire, Ville de Montreuil" }, { key: "Reference", value: "FAC-2611-0412" }, { key: "Due", value: "Thu 10 Dec" },
        { key: "Paid", value: s.paid ? `${paidDay} · marked ${surf(s.paidVia)}` : "Not yet" },
        { key: "Reminder", value: s.paid ? "Cancelled when you marked it paid" : `${rem}, 18:00 · Telegram › Budget${s.earlier ? " (moved by v4)" : ""}` },
        { key: "Receipt", value: rec, highlight: recState === "q" },
      ],
      domain_block: null, evidence, handoffs: h,
      actions: !s.paid ? [{ id: "mark_paid", label: "Mark paid", variant: "primary" }] : !s.receipt ? [{ id: "undo_paid", label: "Undo “paid”", variant: "ghost" }] : [],
      updated_at: s.paidAt ?? at(28, "18:23"),
    };
  }

  // Budget: the canteen bill, already done.
  {
    const got = amb && s.rAns === "canteen";
    const q = amb && !s.rAns;
    const h: WorkItem["handoffs"] = [
      { at: "2026-11-26T09:05:00+01:00", actor: P("budget"), text: "Created this item from the canteen invoice. Next move: you." },
      { at: "2026-11-29T20:12:00+01:00", actor: YOU, text: "Marked it paid in Telegram. Item done." },
    ];
    if (got) h.push({ at: s.rAt, actor: YOU, text: "Answered: receipt R-1207 belongs here. Attached; the item stays done." });
    I["canteen-nov"] = {
      id: "canteen-nov", icon: "receipt", title: "School canteen · November", domain: "Budget", persona: "budget", workflow: childcare, created_label: "Created Thu 26 Nov from an invoice mail",
      group: "done", status: q ? "Done · 1 question" : got ? "Done · receipt filed" : "Done · paid", tone: q ? "accent" : "ok",
      next: q ? YOU : NOBODY, next_label: q ? "You (one question)" : "Nobody — done",
      waiting: q ? "Which payment receipt R-1207 belongs to" : "Nothing", why: "Paid Sun 29 Nov by card, before any reminder.", when_label: "Paid Sun 29 Nov", short: "Paid",
      facts_title: "Bill",
      facts: [
        { key: "Amount", value: "€148.60" }, { key: "Payee", value: "Régie périscolaire, Ville de Montreuil" }, { key: "Reference", value: "FAC-2611-0398" }, { key: "Due", value: "Mon 7 Dec" },
        { key: "Paid", value: "Sun 29 Nov · card" }, { key: "Reminder", value: "None (paid before it was due)" },
        { key: "Receipt", value: got ? "R-1207 · attached after your answer" : q ? "R-1207 may be this one · waiting for your answer" : "None yet", highlight: q },
      ],
      domain_block: null,
      evidence: [
        { icon: "mail", title: "Invoice mail · Thu 26 Nov, 09:04", sub: "“Facture restauration scolaire — novembre 2026”" },
        { icon: "flow", title: "Run #40 · Childcare invoices", sub: "Completed", link: { kind: "run", workflow_id: "childcare", label: "Open the run" } },
      ],
      handoffs: h, actions: [], updated_at: s.rAt ?? at(29, "20:12"),
    };
  }

  // Ops: an incident delegated to the team.
  {
    const st = s.incident;
    const closed = s.day >= 4 && (st === "recovered" || st === "approved");
    const incAt = s.incAt ? hm(s.incAt) : "";
    let g: Pick<WorkItem, "group" | "status" | "tone" | "next" | "next_label" | "waiting" | "why" | "when_label" | "short">;
    if (st === "open") g = { group: "you", status: "Needs your approval", tone: "accent", next: YOU, next_label: "You (approval)", waiting: "Your OK to delete one stale lock file", why: "Ops diagnosed it under its mandate. Restarting is within that mandate; deleting a file is not.", when_label: "since 03:12", short: "Approve a repair" };
    else if (closed) g = { group: "done", status: st === "recovered" ? "Closed · recovered on its own" : "Closed · repaired", tone: "ok", next: NOBODY, next_label: "Nobody — done", waiting: "Nothing", why: "Healthy for 24 h, so Ops closed it on Wed 09:41.", when_label: "Closed Wed", short: "Closed" };
    else if (st === "declined") g = { group: "team", status: "Ops watching", tone: "neutral", next: P("ops"), next_label: "Ops", waiting: "Recovery on its own, or your answer when Ops asks again at 18:00", why: "You said not now to the repair.", when_label: "since 03:12", short: "Left as is for now · asks again at 18:00" };
    else g = { group: "team", status: st === "recovered" ? "Recovered · watching" : "Repaired · watching", tone: "ok", next: P("ops"), next_label: "Ops", waiting: "Health checks until Wed 2 Dec, 09:41; then Ops closes the incident", why: st === "recovered" ? "Recovered without intervention. A recovered service stays watched for 24 h." : "Repaired with your approval. A repaired service stays watched for 24 h.", when_label: "until Wed 09:41", short: st === "recovered" ? "Recovered without intervention · watching until Wed 09:41" : "Repaired with your approval · watching until Wed 09:41" };
    let outcome: Extract<WorkItem["domain_block"], { kind: "incident" }>["outcome"] = null;
    if (st === "recovered") outcome = { title: "Recovered without intervention", text: `photo-sync came back at ${incAt}: the NAS index job finished and released the lock. The repair request was withdrawn, so there is nothing to approve.`, tone: "ok", checks: [`health check ${incAt}`, "+5 min", "+10 min"] };
    if (st === "approved") outcome = { title: "Repaired with your approval", text: `Ops removed the lock and restarted photo-sync at ${incAt}. The first sync uploaded 312 photos.`, tone: "ok", checks: ["first sync passed", "health check +5 min"] };
    if (st === "declined") outcome = { title: "Left as is, for now", text: "You said not now. Ops keeps watching and asks again at 18:00 if photo-sync hasn’t recovered.", tone: "muted", checks: [] };
    const h: WorkItem["handoffs"] = [
      { at: at(1, "03:12"), actor: MONITOR, text: "photo-sync failed two health checks. Opened this incident; next move: Ops." },
      { at: at(1, "03:16"), actor: P("ops"), text: "Took it under its mandate: checked the NAS, disk, container and logs." },
      { at: at(1, "09:14"), actor: P("ops"), text: "Found a stale lock. Deleting it is outside the mandate, so asked you in Telegram › Tech." },
    ];
    if (st === "approved") h.push({ at: s.incAt, actor: YOU, text: `Approved ${surf(s.incVia)}.` }, { at: s.incAt, actor: P("ops"), text: "Removed the lock, restarted photo-sync. Watching for 24 h." });
    if (st === "declined") h.push({ at: s.incAt, actor: YOU, text: `Said not now ${surf(s.incVia)}.` });
    if (st === "recovered") h.push({ at: s.incAt, actor: P("ops"), text: s.incWithdrawn ? "Saw it recover on its own. Withdrew the request in both places. Watching for 24 h." : "Saw it recover on its own. Watching for 24 h." });
    if (closed) h.push({ at: at(2, "09:41"), actor: P("ops"), text: "Healthy for 24 h. Closed the incident." });
    I.photo = {
      id: "photo", icon: "server", title: "Photo backup sync stopped", domain: "Home tech", persona: "ops", workflow: { id: "monitor", name: "Home services monitor" }, created_label: "Opened Tue 03:12 by the Home services monitor",
      ...g,
      facts_title: "Incident",
      facts: [
        { key: "Service", value: "photo-sync on the home NAS" }, { key: "Since", value: "Tue 1 Dec, 03:12" },
        { key: "Impact", value: st === "open" || st === "declined" ? "Phone photos not backed up since 03:12" : "Back to normal; the backlog synced" },
        { key: "Detected by", value: "Home services monitor · every 5 min" }, { key: "Mandate", value: "Ops may check and restart; asks before deleting files" },
      ],
      domain_block: {
        kind: "incident",
        checks: [
          { ok: true, text: "NAS reachable", sub: "ping 2 ms", at: at(1, "03:15") },
          { ok: true, text: "Disk space", sub: "41% of 4 TB used", at: at(1, "03:15") },
          { ok: false, text: "Container photo-sync", sub: "exited (code 1); restart refused 3 times", at: at(1, "03:16") },
          { ok: false, text: "Lock file", sub: "/data/.sync.lock, held by the run that crashed at 03:12", at: at(1, "09:12") },
          { ok: null, text: "Last log line", sub: "\"another sync is running (lock held), exiting\"", at: at(1, "09:12") },
        ],
        proposal: st === "open" ? {
          command: "rm /data/.sync.lock && docker restart photo-sync",
          why: "The lock belongs to the run that crashed at 03:12, so every new run refuses to start.",
          mandate: "Ops may restart services on its own. Deleting a file needs you.",
          risk: "Low: the lock holds no data, and no sync process is running.",
          decision_id: "repair",
          footer: "Also asked in Telegram › Tech. If the service recovers first, this request withdraws itself.",
        } : null,
        outcome,
      },
      evidence: [
        { icon: "server", title: "Monitor run #8802 · 03:12", sub: "two failed health checks in a row" },
        { icon: "doc", title: "photo-sync.log, last 40 lines", sub: "kept with the incident" },
        { icon: "flow", title: "Home services monitor", sub: "The workflow that opened this incident", link: { kind: "workflow", workflow_id: "monitor", label: "Open the workflow" } },
      ],
      handoffs: h, actions: [], updated_at: s.incAt ?? at(1, "09:14"),
    };
  }

  // Shopping: a watch, not an obligation.
  {
    const off = offerState(s);
    const hist = [["24 Nov", 289], ["26 Nov", 279], ["28 Nov", 279], ["30 Nov", 269], ["1 Dec", 229]] as [string, number][];
    if (s.day >= 4) hist.push(["4 Dec", 279]);
    const h: WorkItem["handoffs"] = [
      { at: "2026-11-18T19:02:00+01:00", actor: YOU, text: "Asked in Telegram › Shopping: “watch the Kestrel 20 for Léo, under 260”." },
      { at: "2026-11-18T19:03:00+01:00", actor: P("shop"), text: "Created this watch: 3 shops, every morning, until Sat 19 Dec." },
      { at: null, at_label: "19–30 Nov", actor: P("shop"), text: "12 checks, nothing under the target. Digest only, no message to you." },
      { at: at(1, "08:00"), actor: P("shop"), text: "Cycles Martin at €229: suggested until Thu 3 Dec, in Shopping and on Today." },
    ];
    if (off === "dismissed") h.push({ at: s.offerAt, actor: YOU, text: "Hid the suggestion. The watch continues." });
    if (off === "expired") h.push({ at: at(3, "23:59"), actor: P("shop"), text: "The offer ended; the suggestion expired without a reminder. Still watching." });
    I.bike = {
      id: "bike", icon: "tag", title: "Kestrel 20 kids’ bike for Léo", domain: "Shopping", persona: "shop", workflow: { id: "bike", name: "Price watch" }, created_label: "Created Wed 18 Nov from your message in Shopping",
      group: "watching", status: "Watching", tone: "neutral", next: P("shop"), next_label: "Shopper", waiting: "A price under €260 at one of 3 shops", why: "You asked on 18 Nov. Shopper suggests; it never buys. Offers expire on their own.", when_label: "until Sat 19 Dec", short: "Watching for under €260 · next check tomorrow 08:00",
      facts_title: "Watch",
      facts: [{ key: "Item", value: "Kestrel 20 kids’ bike, blue or green" }, { key: "Target", value: "Under €260" }, { key: "Shops", value: "Cycles Martin, Vélo Centre, kestrel.example" }, { key: "Checks", value: "Every day at 08:00" }, { key: "Until", value: "Sat 19 Dec (Léo’s birthday)" }],
      domain_block: {
        kind: "watch", target: 260, currency: "€",
        history: hist.map(([label, price]) => ({ label, price })),
        offers: [{
          title: "Cycles Martin · €229", state: off,
          state_label: off === "active" ? "until Thu 3 Dec" : off === "expired" ? "expired" : "hidden by you",
          sub: off === "active" ? "On Today under “Worth a look”." : off === "expired" ? "Ended Thu 3 Dec, 23:59. It left Today on its own; nothing asked you about it." : "You hid it. It would have ended Thu 3 Dec.",
        }],
      },
      evidence: [
        { icon: "message", title: "Your message · Wed 18 Nov", sub: "“watch the Kestrel 20 for Léo, under 260”, in Shopping" },
        { icon: "tag", title: "Cycles Martin product page", sub: "checked Tue 08:00 · €229 (was €279)" },
        { icon: "flow", title: "Price watch", sub: "Daily check at 08:00", link: { kind: "workflow", workflow_id: "bike", label: "Open the workflow" } },
      ],
      handoffs: h,
      actions: off === "active"
        ? [{ id: "open_offer", label: "Open offer", variant: "primary" }, { id: "dismiss_offer", label: "Not now", variant: "default" }, { id: "change_target", label: "Change target", variant: "ghost" }]
        : [{ id: "change_target", label: "Change target", variant: "default" }, { id: "stop_watching", label: "Stop watching", variant: "ghost" }],
      updated_at: s.day >= 4 ? at(4, "08:00") : at(1, "08:00"),
    };
  }

  // Family: the swimming club form; the Coordinator drafts, the owner signs.
  {
    const ready = s.day >= 4;
    let g: Pick<WorkItem, "group" | "status" | "tone" | "next" | "next_label" | "waiting" | "why" | "when_label" | "short">;
    if (s.swimDone) g = { group: "done", status: "Done · sent", tone: "ok", next: NOBODY, next_label: "Nobody — done", waiting: "Nothing", why: "Signed and sent to the club.", when_label: "Done Fri", short: "Sent" };
    else if (ready) g = { group: "you", status: "Your move · closes Fri 11 Dec", tone: "accent", next: YOU, next_label: "You", waiting: "Your signature on the filled form", why: "Only you can sign for Léa. The Coordinator filled it from last year’s form.", when_label: "Fri 11 Dec", short: "Sign the form" };
    else g = { group: "team", status: "Coordinator drafting", tone: "neutral", next: P("coord"), next_label: "Coordinator", waiting: "Finishing the draft from last year’s form; ready for your signature Thu", why: "Registration closes Fri 11 Dec. You asked on Sun 29 Nov.", when_label: "ready Thu", short: "Drafting from last year’s form · ready Thu" };
    const h: WorkItem["handoffs"] = [
      { at: "2026-11-29T10:12:00+01:00", actor: YOU, text: "Asked in General: “renew Léa’s swimming, same as last year”." },
      { at: "2026-11-29T10:13:00+01:00", actor: P("coord"), text: "Created this item; found last year’s form in Documents." },
    ];
    if (ready) h.push({ at: at(3, "17:40"), actor: P("coord"), text: "Draft ready. Next move: you." });
    if (s.swimDone) h.push({ at: s.swimAt, actor: YOU, text: "Signed; the Coordinator sent it to the club." });
    I.swim = {
      id: "swim", icon: "doc", title: "Léa’s swimming club renewal", domain: "Family", persona: "coord", workflow: null, created_label: "Created Sun 29 Nov from your message in General",
      ...g,
      facts_title: "Form",
      facts: [{ key: "Club", value: "AS Montreuil Natation" }, { key: "Closes", value: "Fri 11 Dec" }, { key: "Fee", value: "€185 · you pay with the club’s link" }, { key: "Changed fields", value: ready ? "Group (Dauphins 2), medical certificate date" : "Being checked" }],
      domain_block: null,
      evidence: [{ icon: "doc", title: "renouvellement-natation-2027.pdf", sub: ready ? "Filled, waiting for your signature" : "Draft" }, { icon: "doc", title: "Last year’s form (Documents › Léa)", sub: "Used as the source" }],
      handoffs: h, actions: ready && !s.swimDone ? [{ id: "sign", label: "Mark signed and sent", variant: "primary" }] : [],
      updated_at: s.swimAt ?? (ready ? at(3, "17:40") : at(29, "10:13")),
    };
  }

  // Budget, waiting on an outside party.
  {
    const fri = s.day >= 4;
    const h: WorkItem["handoffs"] = [
      { at: "2026-11-25T20:30:00+01:00", actor: YOU, text: "Asked in Budget to compare before the renewal." },
      { at: "2026-11-27T09:00:00+01:00", actor: P("budget"), text: "Sent the quote request you approved. Next move: Assurmut." },
    ];
    if (fri) h.push({ at: at(4, "09:00"), actor: P("budget"), text: "No answer after a week: sent the follow-up." });
    I.ins = {
      id: "ins", icon: "shield", title: "Car insurance renewal", domain: "Budget", persona: "budget", workflow: null, created_label: "Created Wed 25 Nov from your message in Budget",
      group: "outside", status: "Waiting on Assurmut", tone: "neutral", next: ASSURMUT, next_label: "Assurmut (insurer)",
      waiting: fri ? "A renewal quote; Budget chased them this morning" : "A renewal quote, requested Fri 27 Nov", why: "Your policy renews Fri 15 Jan; you want to compare before then.", when_label: "renews 15 Jan",
      short: fri ? "Chased Assurmut this morning · waiting for the quote" : "Waiting on Assurmut’s quote · chases Fri 4 Dec",
      facts_title: "Renewal",
      facts: [{ key: "Renews", value: "Fri 15 Jan 2027" }, { key: "Current", value: "Assurmut · €612 a year" }, { key: "Asked", value: "Quote requested Fri 27 Nov, from a draft you approved" }, { key: "Chase", value: fri ? "Sent Fri 4 Dec, 09:00" : "Fri 4 Dec if nothing arrives" }],
      domain_block: null,
      evidence: [{ icon: "mail", title: "Quote request · Fri 27 Nov", sub: "sent from the Family mailbox" }, { icon: "doc", title: "attestation-2026.pdf", sub: "Current policy" }],
      handoffs: h, actions: [], updated_at: fri ? at(4, "09:00") : at(27, "09:00"),
    };
  }

  // Done earlier.
  I.elec = {
    id: "elec", icon: "receipt", title: "Electricity bill · October", domain: "Budget", persona: "budget", workflow: null, created_label: "Created Tue 10 Nov from an invoice mail",
    group: "done", status: "Done · paid", tone: "ok", next: NOBODY, next_label: "Nobody — done", waiting: "Nothing", why: "Paid by direct debit on Tue 24 Nov; receipt filed.", when_label: "Done 24 Nov", short: "Paid",
    facts_title: "Bill", facts: [{ key: "Amount", value: "€86.40" }, { key: "Paid", value: "Tue 24 Nov · direct debit" }, { key: "Receipt", value: "Filed with the bill" }],
    domain_block: null, evidence: [{ icon: "mail", title: "Invoice mail · Tue 10 Nov", sub: "Family mailbox" }],
    handoffs: [{ at: "2026-11-10T08:00:00+01:00", actor: P("budget"), text: "Created the item; direct debit, so no reminder." }, { at: at(24, "08:00"), actor: P("budget"), text: "Saw the debit confirmation. Item done." }],
    actions: [], updated_at: at(24, "08:00"),
  };
  I.passport = {
    id: "passport", icon: "calendar", title: "Passport renewal appointment", domain: "Family", persona: "coord", workflow: null, created_label: "Created Mon 16 Nov",
    group: "done", status: "Done · booked", tone: "ok", next: NOBODY, next_label: "Nobody — done", waiting: "Nothing", why: "Booked for Sat 12 Dec, 10:30, at the Mairie.", when_label: "Done 20 Nov", short: "Booked",
    facts_title: "Appointment", facts: [{ key: "When", value: "Sat 12 Dec, 10:30" }, { key: "Where", value: "Mairie de Montreuil" }, { key: "Bring", value: "Old passport, photo, proof of address" }],
    domain_block: null, evidence: [{ icon: "mail", title: "Booking confirmation · Fri 20 Nov", sub: "Family mailbox" }],
    handoffs: [{ at: "2026-11-20T12:00:00+01:00", actor: YOU, text: "Booked it yourself; the Coordinator filed the confirmation." }],
    actions: [], updated_at: "2026-11-20T12:00:00+01:00",
  };
  return I;
}

export const ITEM_ORDER = ["inv-nov", "photo", "swim", "ins", "bike", "canteen-nov", "passport", "elec"];

export function offerState(s: State): "active" | "dismissed" | "expired" {
  return s.offer === "dismissed" ? "dismissed" : s.day >= 4 ? "expired" : "active";
}

// ---------- decisions ----------

export function decisions(s: State): Decision[] {
  const out: Decision[] = [];
  const paidDay = s.paidAt ? dayShort(s.paidAt) : "Tue 1 Dec";
  const common = { withdrawn: null, outcome: null, undoable: false, closed_at: null, related_item_ids: [] as string[] };

  {
    const d: Decision = {
      ...common, id: "pay", kind: "your_move", asker: "budget", domain: "Budget", item_id: "inv-nov", title: "Pay after-school care · November",
      context: `€148.60 to the Régie périscolaire, by Thu 10 Dec. If it’s still open, Budget reminds you ${s.earlier ? "Sun 6 Dec" : "Tue 8 Dec"} at 18:00.`,
      evidence: [{ icon: "doc", text: "facture-FAC-2611-0412.pdf" }, { icon: "mail", text: "mail of Fri 28 Nov" }],
      options: [{ id: "paid", label: "Mark paid", variant: "primary" }],
      also_asked_in: "Telegram › Budget", footer: "Marking it paid stops the reminder. A later receipt attaches without reopening it.", footer_icon: "bell",
      when_label: "due Thu 10 Dec", asked_at: at(28, "18:23"), state: "open", answer: null,
    };
    if (s.paid && s.paidAt) {
      d.state = "answered";
      d.answer = { option_id: "paid", label: "Mark paid", via: s.paidVia ?? "web", at: s.paidAt };
      d.outcome = s.paidVia === "telegram"
        ? { text: "Marked paid in Telegram", sub: "Closed here too. Budget cancelled the reminder.", tone: "ok" }
        : { text: "Marked paid", sub: "Budget cancelled the reminder and said so in Telegram › Budget.", tone: "ok" };
      d.undoable = !s.receipt;
      d.closed_at = s.paidAt;
    }
    out.push(d);
  }

  if (s.receipt === "ambiguous" && s.receiptAt) {
    const d: Decision = {
      ...common, id: "rcpt", kind: "question", asker: "budget", domain: "Budget", item_id: "inv-nov", related_item_ids: ["canteen-nov"],
      title: "Which payment is receipt R-1207 for?",
      context: `The Régie sent a receipt for €148.60, paid ${paidDay}. It has no invoice number, and two November payments match that amount.`,
      evidence: [{ icon: "receipt", text: "R-1207 · €148.60 · “Règlement reçu le 01/12/2026”" }],
      options: [
        { id: "after", label: "After-school care · Nov", sub: `paid ${paidDay}, transfer`, variant: "choice" },
        { id: "canteen", label: "School canteen · Nov", sub: "paid Sun 29 Nov, card", variant: "choice" },
        { id: "neither", label: "Neither", sub: "file it in Documents only", variant: "choice" },
      ],
      also_asked_in: "Telegram › Budget", footer: "Also asked in Telegram › Budget. One answer closes both.", footer_icon: "send",
      when_label: `asked ${hm(s.receiptAt)}`, asked_at: s.receiptAt, state: "open", answer: null,
    };
    if (s.rAns && s.rAt) {
      d.state = "answered";
      d.answer = { option_id: s.rAns, label: RLAB[s.rAns], via: s.rVia ?? "web", at: s.rAt };
      d.outcome = { text: `Answered${s.rVia === "telegram" ? " in Telegram" : ""}: ${RLAB[s.rAns]}`, sub: s.rVia === "telegram" ? "Closed here too. One answer, both places." : "Telegram › Budget now shows the same answer.", tone: "ok" };
      d.closed_at = s.rAt;
    }
    out.push(d);
  }

  {
    const d: Decision = {
      ...common, id: "repair", kind: "approval", asker: "ops", domain: "Home tech", item_id: "photo", title: "Remove a stale lock file and restart photo sync?",
      context: "Photo backup stopped at 03:12. The crashed run left a lock that blocks every new run. Restarting is within Ops’ mandate; deleting a file is not.",
      evidence: [{ icon: "check", text: "NAS reachable" }, { icon: "check", text: "disk 41%" }, { icon: "x", text: "container exited (1)", bad: true }, { icon: "x", text: "lock from the 03:12 run", bad: true }],
      options: [{ id: "approve", label: "Approve", variant: "primary" }, { id: "decline", label: "Not now", variant: "default" }],
      also_asked_in: "Telegram › Tech", footer: "Also asked in Telegram › Tech. If the service recovers first, this request withdraws itself.", footer_icon: "send",
      when_label: "asked 09:14", asked_at: at(1, "09:14"), state: "open", answer: null,
    };
    if (s.incident === "recovered" && s.incWithdrawn && s.incAt) {
      d.state = "withdrawn";
      d.withdrawn = { reason: "Recovered without intervention", at: s.incAt };
      d.outcome = { text: "Withdrawn — recovered without intervention", sub: "photo-sync came back on its own. Nothing to approve; Telegram › Tech says the same.", tone: "muted" };
      d.closed_at = s.incAt;
    } else if (s.incident !== "open" && s.incAt && s.incVia) {
      // Recovered after a "not now": the answer stands, nothing was left to withdraw.
      const declined = s.incident !== "approved";
      d.state = "answered";
      d.answer = { option_id: declined ? "decline" : "approve", label: declined ? "Not now" : "Approve", via: s.incVia, at: s.incAt };
      d.outcome = declined
        ? { text: `Not now${s.incVia === "telegram" ? " (answered in Telegram)" : ""}`, sub: "Ops keeps watching and asks again at 18:00 if photo-sync hasn’t come back.", tone: "muted" }
        : { text: `Approved${s.incVia === "telegram" ? " in Telegram" : ""}`, sub: "Ops removed the lock and restarted photo-sync. The first sync passed.", tone: "ok" };
      d.closed_at = s.incAt;
    }
    out.push(d);
  }

  if (s.day >= 4) {
    const d: Decision = {
      ...common, id: "swim", kind: "your_move", asker: "coord", domain: "Family", item_id: "swim", title: "Sign Léa’s swimming club form",
      context: "The Coordinator filled it from last year’s form. Two fields changed: the group and the medical certificate date.",
      evidence: [{ icon: "doc", text: "renouvellement-natation-2027.pdf" }],
      options: [{ id: "signed", label: "Mark signed and sent", variant: "primary" }],
      also_asked_in: null, footer: "No reminder before Tue 8 Dec.", footer_icon: "bell",
      when_label: "closes Fri 11 Dec", asked_at: at(3, "17:40"), state: "open", answer: null,
    };
    if (s.swimDone && s.swimAt) {
      d.state = "answered";
      d.answer = { option_id: "signed", label: "Mark signed and sent", via: s.swimVia ?? "web", at: s.swimAt };
      d.outcome = { text: "Signed and sent", sub: "The Coordinator sent it to the club with the payment link. Item done.", tone: "ok" };
      d.closed_at = s.swimAt;
    }
    out.push(d);
  }
  return out;
}

// ---------- suggestions, activity, sources ----------

export function suggestions(s: State): Suggestion[] {
  return [{
    id: "kestrel-offer", item_id: "bike", persona: "shop",
    title: "Kestrel 20 at €229, Cycles Martin", price: "€229",
    context: "€31 under your €260 target for Léo’s bike. Back to €279 after Thursday.",
    from_label: "from your bike watch", expires_at: at(3, "23:59"), expires_label: "until Thu 3 Dec",
    state: offerState(s), link: "https://cyclesmartin.example/kestrel-20",
    after_text: "The bike watch continues.",
  }];
}

export function activities(s: State): Activity[] {
  return BASE_EVENTS.concat(s.log).map((e, i) => ({
    id: `a${i}`, at: e.at, actor: e.actor, icon: e.icon, text: e.text, routine: !!e.routine, item_id: e.item ?? null,
  }));
}

export function sources(s: State): Source[] {
  const fri = s.day >= 4;
  const incidentOpen = s.incident === "open" || s.incident === "declined";
  return [
    { id: "mailbox", label: "Family mailbox", address: "famille@messagerie-familiale.example", state: "ok", checked_at: fri ? at(4, "08:58") : at(1, "08:58"), last_ok_at: fri ? at(4, "08:58") : at(1, "08:58"), summary: "nothing new", detail: null, fix: null },
    s.entOk && s.entAt
      ? { id: "portal", label: "School portal", address: null, state: "ok", checked_at: s.entAt, last_ok_at: s.entAt, summary: "nothing new", detail: `Checked at ${hm(s.entAt)}: nothing new since Mon 18:04. It joins the sources checked fine.`, fix: null }
      : { id: "portal", label: "School portal", address: null, state: "couldnt_check", checked_at: fri ? at(4, "08:00") : at(1, "09:00"), last_ok_at: at(30, "18:04"), summary: "couldn’t check since Mon 18:04", detail: "Sign-in expired. Last successful check Mon 30 Nov, 18:04; every try since 07:00 failed. Messages from school may be waiting.", fix: { id: "reconnect", label: "Reconnect" } },
    { id: "services", label: "Home services", address: null, state: "ok", checked_at: fri ? at(4, "09:14") : at(1, "09:14"), last_ok_at: fri ? at(4, "09:14") : at(1, "09:14"), summary: incidentOpen ? "photo-sync down" : "healthy", detail: null, fix: null },
    { id: "shops", label: "Shop prices", address: null, state: "ok", checked_at: fri ? at(4, "08:00") : at(1, "08:00"), last_ok_at: fri ? at(4, "08:00") : at(1, "08:00"), summary: "3 shops", detail: null, fix: null },
  ];
}

export function todaySummary(s: State, I: Record<string, WorkItem>): TodaySummary {
  const needs = decisions(s).filter((d) => d.state === "open").length;
  const team = Object.values(I).filter((it) => it.group === "team" || it.group === "outside" || it.group === "watching").length;
  return { day_title: s.day >= 4 ? "Friday 4 December" : "Tuesday 1 December", needs_count: needs, team_count: team, bad_sources: sources(s).filter((x) => x.state !== "ok").length };
}

// ---------- workflows ----------

export function workflows(s: State): Workflow[] {
  const v = currentVersion(s);
  const can: Workflow["permissions"]["may"] = ["Read Régie mail in the Family mailbox", "Create bill items", "Schedule reminders", "Post in Budget"].map((text) => ({ text }));
  if (s.delRule) can.push({ text: s.delRule === "trash" ? "Move Régie confirmations to Trash" : "Delete Régie confirmations", new: true });
  const incOpen = s.incident === "open" || s.incident === "declined";
  const W = (w: Omit<Workflow, "steps" | "file" | "has_graph" | "no_graph_text"> & { has_graph?: boolean; no_graph_text?: string | null }): Workflow => ({
    ...w, file: `workflows/${w.id === "childcare" ? "childcare-invoices" : w.id}.toml`, steps: steps(s, w.id),
    has_graph: !!w.has_graph,
    no_graph_text: w.has_graph ? null : w.no_graph_text ?? "This workflow has no decision flow: it only schedules, checks and records.",
  });
  const modelled = "This workflow has a decision flow; its graph is modelled for Childcare invoices only in this preview. It opens in the same canvas.";
  return [
    W({ id: "childcare", name: "Childcare invoices", persona: "budget", state: "active", version: `v${v}`, trigger: "When the Régie périscolaire emails an invoice or a receipt", last_run: s.receipt && s.receiptAt ? `Today ${hm(s.receiptAt)} · receipt handled` : "Fri 28 Nov, 18:22 · bill created", permissions: { may: can, never: ["Pay", s.delRule === "trash" ? "Delete mail permanently" : s.delRule ? "Touch other senders’ mail" : "Delete or move mail"] }, has_graph: true }),
    W({ id: "bike", name: "Price watch", persona: "shop", state: "active", version: "v2", trigger: "Every day at 08:00, for each watch you set", last_run: s.day >= 4 ? "Fri 08:00 · nothing under target" : "Today 08:00 · 1 suggestion", permissions: { may: ["Read prices on listed shops", "Suggest, with an expiry", "Post in Shopping"].map((text) => ({ text })), never: ["Buy", "Create accounts"] }, no_graph_text: modelled }),
    W({ id: "monitor", name: "Home services monitor", persona: "ops", state: "active", version: "v5", trigger: "Every 5 min · photo-sync, Nextcloud, Home Assistant", last_run: incOpen ? "Today 09:14 · 1 incident open" : "Today · all healthy", permissions: { may: ["Read service health and logs", "Restart containers", "Open and close incidents", "Post in Tech"].map((text) => ({ text })), never: ["Delete files", "Change configuration"] } }),
    W({ id: "backup", name: "Nightly backup check", persona: "ops", state: "active", version: "v2", trigger: "Every night at 03:30", last_run: `${today(s)} 03:30 · OK · activity only, no work item`, permissions: { may: [{ text: "Run restic check (read-only)" }], never: ["Prune or delete snapshots"] } }),
    W({ id: "digest", name: "Morning digest", persona: "coord", state: "active", version: "v1", trigger: "Every day at 07:30, to Telegram › General", last_run: `${today(s)} 07:30 · sent`, permissions: { may: [{ text: "Read work items, timeline and source health" }, { text: "Post in General" }], never: ["Ask questions on behalf of another persona"] } }),
    W({ id: "portal", name: "School portal messages", persona: "coord", state: s.entOk ? "active" : "failing", version: "v1", trigger: "Every hour, 07:00–21:00", last_run: s.entOk && s.entAt ? `Today ${hm(s.entAt)} · nothing new` : "Failing since 07:00 · sign-in expired · last OK Mon 18:04", permissions: { may: [{ text: "Sign in to the school portal (read-only)" }, { text: "Create items for forms and trips" }], never: ["Reply to teachers"] }, no_graph_text: modelled }),
    W({ id: "calendar", name: "School calendar reminders", persona: "coord", state: "draft", version: "draft", trigger: "Sundays at 18:00, from the school calendar", last_run: "Not active · 4 of 4 test cases pass", permissions: { may: [{ text: "Read the school calendar (ICS)" }, { text: "Create items for things to prepare" }], never: ["Edit the calendar"] }, no_graph_text: modelled }),
    W({ id: "meters", name: "Meter readings", persona: "budget", state: "paused", version: "v1", trigger: "On the 1st of each month", last_run: "Paused by you on 12 Nov: “until the move”", permissions: { may: [{ text: "Ask you for a meter photo" }, { text: "Send the reading to the supplier" }], never: ["Change the contract"] } }),
  ];
}

function steps(s: State, id: string): WorkflowStep[] {
  const e = s.edit;
  const prevE = !!e && e.step === 2 && e.scn === "earlier";
  const prevD = !!e && e.step === 2 && e.scn === "delete";
  if (id === "childcare") {
    const offAfter = (prevE ? e?.choice : s.earlierScope) === "after";
    const four = prevE || s.earlier;
    const st: WorkflowStep[] = [
      { kind: "event", title: "On a mail from the Régie", sub: "Family mailbox · from regie-periscolaire@montreuil.example" },
      { kind: "flow", title: "Decision flow: classify-mail", sub: "invoice · receipt · reminder · other. One choice, under a second.", link: "decision-flow" },
      { kind: "create", title: "If invoice: create a bill item", sub: "Next move: you. Amount, due date and the PDF as evidence." },
      {
        kind: "schedule", title: "Schedule a reminder",
        sub: `${four ? (offAfter ? "4 days before the due date for after-school care, 2 days for other bills" : "4 days before the due date") : "2 days before the due date"}, 18:00, in Telegram › Budget`,
        ...(prevE ? { tag: { text: "changed in preview", tone: "accent" as const } } : s.earlier ? { tag: { text: "changed in v4", tone: "accent" as const } } : {}),
      },
      { kind: "wait", title: "Wait for “paid”, or for the due date", sub: "Paid → cancel the reminder and close the item. Due date passes → ask once in Budget." },
      { kind: "wait", title: "Wait for the receipt, up to 30 days", sub: "A receipt never reopens a done item." },
      { kind: "call", title: "Call workflow: match-receipt", sub: "Attaches the receipt, or asks you once with the candidates." },
    ];
    if (prevD || s.delRule) {
      const del = (prevD ? e?.choice : s.delRule) === "delete";
      st.push({
        kind: "act", title: del ? "Delete the Régie confirmation mail" : "Move the Régie confirmation mail to Trash",
        sub: `Only after the receipt PDF is saved in Documents › School. ${del ? "Permanent." : "Recoverable for 30 days."}`,
        tag: { text: prevD ? "new in preview · new permission" : "new permission, granted", tone: "warn" },
      });
    }
    return st;
  }
  const M: Record<string, WorkflowStep[]> = {
    bike: [{ kind: "schedule", title: "Every day at 08:00", sub: "For each active watch." }, { kind: "act", title: "Read the price at each listed shop", sub: "3 shops for the Kestrel 20." }, { kind: "flow", title: "Decision flow: is-good-offer", sub: "under target · near target · not interesting", link: "decision-flow" }, { kind: "create", title: "If under target: a suggestion with an expiry", sub: "It expires with the offer, without a reminder. The watch continues." }, { kind: "record", title: "Otherwise: a line in the digest", sub: "No message, no task." }],
    monitor: [{ kind: "schedule", title: "Every 5 minutes", sub: "photo-sync, Nextcloud, Home Assistant." }, { kind: "act", title: "Health check each service", sub: "Read-only." }, { kind: "record", title: "Healthy: record the state", sub: "Only changes reach the digest." }, { kind: "create", title: "Two failures in a row: open an incident", sub: "Next move: Ops, under its mandate." }, { kind: "call", title: "Call workflow: ops-investigate", sub: "Checks, then repairs within the mandate or asks you." }, { kind: "wait", title: "Wait for 24 h of health", sub: "Then close the incident. A recovery withdraws open questions." }],
    backup: [{ kind: "schedule", title: "Every night at 03:30", sub: "" }, { kind: "act", title: "Verify the 3 latest snapshots (restic check)", sub: "Read-only." }, { kind: "record", title: "All verified: record an activity", sub: "Shown in the timeline and the digest. No work item." }, { kind: "call", title: "A check fails: call workflow open-incident", sub: "The incident goes to Ops." }],
    digest: [{ kind: "schedule", title: "Every day at 07:30", sub: "" }, { kind: "act", title: "Gather work, activities and source health", sub: "A source that couldn’t be checked is said so, never shown as “nothing new”." }, { kind: "act", title: "Post the digest in General", sub: "No questions: those go to the owning topic." }],
    portal: [{ kind: "schedule", title: "Every hour, 07:00–21:00", sub: "" }, { kind: "act", title: "Sign in and read new messages", sub: s.entOk ? "Signed in." : "Failing: sign-in expired. Source marked “couldn’t check”.", ...(s.entOk ? {} : { tag: { text: "failing", tone: "warn" as const } }) }, { kind: "flow", title: "Decision flow: school-message", sub: "form to return · trip · information", link: "decision-flow" }, { kind: "create", title: "Form or trip: create an item for you", sub: "With the due date and the attachment." }, { kind: "record", title: "Information: a line in the digest", sub: "" }],
    calendar: [{ kind: "schedule", title: "Sundays at 18:00", sub: "A calendar-based workflow: no mail involved." }, { kind: "act", title: "Read next week from the school calendar (ICS)", sub: "" }, { kind: "flow", title: "Decision flow: needs-prep", sub: "bring something · no school · form due · nothing", link: "decision-flow" }, { kind: "create", title: "Something to prepare: an item for you, due the day before", sub: "Same work item pattern as bills." }, { kind: "record", title: "Otherwise: a line in Monday’s digest", sub: "No task." }],
    meters: [{ kind: "schedule", title: "On the 1st of each month", sub: "Paused." }, { kind: "ask", title: "Ask you for a meter photo, in Budget", sub: "" }, { kind: "act", title: "Send the reading to the supplier", sub: "" }],
  };
  return M[id] ?? [];
}

export function runs(s: State, id: string): Run[] {
  if (id === "childcare") {
    const R: Run[] = [];
    if (s.receipt && s.receiptAt) R.push({
      id: "#42", when_label: `Today ${hm(s.receiptAt)}`, title: "Receipt mail R-1207",
      path: s.receipt === "clear" ? "mail › classify-mail = receipt › match-receipt = 1 candidate › attached · completed" : `mail › classify-mail = receipt › match-receipt = 2 candidates › asked you${s.rAns ? ` › answered ${surf(s.rVia)} · completed` : " › waiting for your answer"}`,
      status: s.receipt === "clear" || s.rAns ? "completed" : "waiting", item_id: "inv-nov",
    });
    R.push({ id: "#41", when_label: "Fri 28 Nov 18:22", title: "Invoice mail · after-school, November", path: `mail › classify-mail = invoice › bill created › reminder scheduled${s.paid ? " › marked paid › reminder cancelled · completed" : " › waiting for “paid” or Thu 10 Dec"}`, status: s.paid ? "completed" : "waiting", item_id: "inv-nov" });
    R.push({ id: "#40", when_label: "Thu 26 Nov 09:05", title: "Invoice mail · canteen, November", path: "mail › classify-mail = invoice › bill created › marked paid Sun 29 Nov · completed", status: "completed", item_id: "canteen-nov" });
    R.push({ id: "#39", when_label: "Mon 2 Nov 18:40", title: "Invoice mail · after-school, October", path: "mail › invoice › bill created › reminder sent Thu 5 Nov › paid › receipt attached 12 Nov · completed", status: "completed", item_id: null });
    return R;
  }
  const incOpen = s.incident === "open" || s.incident === "declined";
  const M: Record<string, Run[]> = {
    bike: [{ id: "#15", when_label: s.day >= 4 ? "Fri 08:00" : "Tue 08:00", title: "Daily check", path: s.day >= 4 ? "schedule › 3 shops › best €279 › not interesting › digest line" : "schedule › 3 shops › €229 at Cycles Martin › under target › suggestion until Thu 3 Dec", status: "completed", item_id: "bike" }],
    monitor: [{ id: "#8802", when_label: "Tue 03:12", title: "Health checks", path: "schedule › photo-sync failed twice › incident opened › ops-investigate", status: incOpen ? "waiting" : "completed", item_id: "photo" }],
    backup: [{ id: "#212", when_label: "Tue 03:30", title: "Nightly check", path: "schedule › restic check › 3/3 verified › activity recorded (no work item)", status: "completed", item_id: null }],
    digest: [{ id: "#61", when_label: "Tue 07:30", title: "Morning digest", path: "schedule › gather › 1 source not checked (said so) › posted in General", status: "completed", item_id: null }],
    portal: [{ id: "#330", when_label: s.entOk && s.entAt ? `Today ${hm(s.entAt)}` : "Tue 09:00", title: "Hourly check", path: s.entOk ? "schedule › signed in › nothing new" : "schedule › sign-in refused (expired) › source: couldn’t check", status: s.entOk ? "completed" : "failed", item_id: null }],
    calendar: [{ id: "test", when_label: "Draft", title: "Test case: week with a museum trip", path: "ICS › needs-prep = bring something › item “Packed lunch for Léa”, due Wed", status: "passed", item_id: null }],
    meters: [{ id: "#11", when_label: "Sun 1 Nov", title: "Monthly reading", path: "schedule › asked you › photo › sent · completed", status: "completed", item_id: null }],
  };
  return M[id] ?? [];
}

export function decisionGraph(s: State, id: string): DecisionGraph | null {
  if (id !== "childcare") return null;
  const amb = s.receipt === "ambiguous";
  return {
    name: "classify-mail",
    intro: "decides one thing about one mail, in under half a second. It never waits; the workflow around it does.",
    nodes: [
      { id: "trig", type: "TRIGGER", name: "mail.received", body: "from regie-periscolaire@montreuil.example", x: 16, y: 150, ports: ["next"] },
      { id: "kind", type: "CHOICE", name: "mail_kind", body: "What is this mail from the Régie?", x: 214, y: 110, ports: ["invoice", "receipt", "reminder", "other"] },
      { id: "read", type: "NOUL", name: "amount_and_due_read", body: "Are the amount and due date readable?", x: 412, y: 12, ports: ["yes ≥ 0.8", "no"] },
      { id: "create", type: "ACTION", name: "create bill item", body: "next move: you · then the workflow schedules the reminder", x: 610, y: 4, ports: [] },
      { id: "askun", type: "ACTION", name: "ask in Budget", body: "“I couldn’t read this invoice”", x: 610, y: 120, ports: [] },
      { id: "match", type: "SUB-FLOW", name: "match-receipt", body: "attach to one paid bill, or ask you once", x: 412, y: 178, ports: ["attached", "asked"] },
      { id: "log", type: "ACTION", name: "log only", body: "reminders and other mail: a digest line", x: 412, y: 312, ports: [] },
    ],
    wires: [
      { from: "trig", port: 0, to: "kind" }, { from: "kind", port: 0, to: "read" }, { from: "kind", port: 1, to: "match" },
      { from: "kind", port: 2, to: "log" }, { from: "kind", port: 3, to: "log" }, { from: "read", port: 0, to: "create" }, { from: "read", port: 1, to: "askun" },
    ],
    samples: [
      {
        id: "invoice", label: "Invoice mail · run #41", taken: ["trig:0>kind", "kind:0>read", "read:0>create"],
        reached: { trig: "matched · 1 ms", kind: "invoice 0.94 · 188 ms", read: "yes 0.97 · 214 ms", create: "done" },
        path: "mail.received › mail_kind = invoice › amount_and_due_read = yes › create bill item", stats: "run #41 · 2 Instinct calls · 403 ms",
      },
      {
        id: "receipt", label: s.receipt ? "Receipt mail · run #42" : "Receipt mail · sample", taken: ["trig:0>kind", "kind:1>match"],
        reached: { trig: "matched · 1 ms", kind: "receipt 0.91 · 176 ms", match: amb ? (s.rAns ? "asked › answered" : "asked you · 2 candidates") : "attached · 1 candidate" },
        path: `mail.received › mail_kind = receipt › match-receipt › ${amb ? (s.rAns ? "asked you › answered" : "asked you") : "attached"}`,
        stats: s.receipt ? "run #42 · 1 Instinct call + sub-flow · 361 ms" : "sample receipt · not run yet",
      },
    ],
  };
}

// ---------- the Coordinator edit ----------

export function editSuggestions(s: State, id: string): EditSuggestions {
  if (id !== "childcare") return { lead: "In this preview, conversational edits are modelled on Childcare invoices.", items: [] };
  const e = s.edit;
  return {
    lead: e && e.step === 3 ? "Make another change:" : "Try one of these requests:",
    items: [
      { id: "earlier", label: "Remind me two days earlier", active: s.earlier },
      { id: "delete", label: "Delete confirmation emails after keeping the receipt", active: !!s.delRule },
    ],
  };
}

export function workflowEdit(s: State, id: string): WorkflowEdit | null {
  const e = s.edit;
  if (!e || id !== "childcare" || e.step === 4) return null;
  const msgs: WorkflowEdit["messages"] = [];
  const coord = P("coord");
  const nextV = `v${currentVersion(s) + 1}`;
  const curV = `v${currentVersion(s)}`;
  const out: WorkflowEdit = { id: e.id, workflow_id: id, request: e.request, phase: e.step === 1 ? "clarify" : e.step === 2 ? "review" : "active", messages: msgs, proposal: null, done: null };
  if (e.scn === "other") {
    msgs.push({ actor: YOU, text: e.request });
    msgs.push({ actor: coord, text: "I can draft that, but in this preview I only model two changes to Childcare invoices: reminding you earlier, and removing Régie confirmations once the receipt is kept." });
    return out;
  }
  if (e.step === 3) {
    out.done = {
      title: `Childcare invoices v${e.version} is active`,
      text: e.scn === "earlier"
        ? s.paid ? "Reminders now go 4 days before the due date. No open bill was affected." : "Reminders now go 4 days before the due date. The November reminder moved to Sun 6 Dec; Budget said so in Telegram."
        : `Budget may now ${s.delRule === "delete" ? "delete" : "move to Trash"} Régie confirmations once the receipt is saved. The new permission shows on the workflow and on Budget’s card.`,
    };
    return out;
  }
  if (e.scn === "earlier") {
    msgs.push({ actor: YOU, text: "Remind me two days earlier." });
    msgs.push({ actor: coord, text: "Today the reminder goes 2 days before the due date, at 18:00, in Budget. Two days earlier makes it 4 days before. For every bill in this workflow, or only after-school care?", ...(e.step === 1 ? { options: [{ id: "all", label: "Every bill in this workflow", sub: "after-school care and canteen" }, { id: "after", label: "Only after-school care", sub: "canteen stays at 2 days" }] } : {}) });
    if (e.step === 2) msgs.push({ actor: YOU, text: e.choice === "all" ? "Every bill in this workflow." : "Only after-school care." });
  } else {
    msgs.push({ actor: YOU, text: "Delete the confirmation emails after keeping the receipt." });
    msgs.push({ actor: coord, text: "That is a new permission: today Budget can read the Régie’s mail and never remove it. I’d save the receipt PDF to Documents › School first, then remove the confirmation, only for mail from the Régie. Trash, or permanent?", ...(e.step === 1 ? { options: [{ id: "trash", label: "Move to Trash, Régie only", sub: "recommended · recoverable for 30 days" }, { id: "delete", label: "Delete permanently", sub: "can’t be undone" }] } : {}) });
    if (e.step === 2) msgs.push({ actor: YOU, text: e.choice === "trash" ? "Trash, Régie only." : "Delete permanently." });
  }
  if (e.step === 2) {
    msgs.push({ actor: coord, text: "Here is the change. I replayed it on the last invoices and on edge cases. Nothing is active yet." });
    const L = (sign: " " | "+" | "-", text: string) => ({ sign, text });
    if (e.scn === "earlier") {
      const tests = [
        { name: "After-school, November · due Thu 10 Dec", result: "reminder Sun 6 Dec, 18:00 (was Tue 8 Dec)", pass: true },
        { name: "Canteen, November · due Mon 7 Dec", result: e.choice === "all" ? "reminder Thu 3 Dec, 18:00 (was Sat 5 Dec)" : "unchanged: Sat 5 Dec, 18:00", pass: true },
        { name: "Invoice arrives 3 days before it is due", result: "reminder at once, never in the past", pass: true },
        { name: "Paid before the reminder", result: "nothing sent", pass: true },
      ];
      out.proposal = {
        classification: "ordinary", banner_title: "Ordinary change", banner_text: "Same permissions. Only the timing of a reminder changes.",
        from_version: curV, to_version: nextV, file: "workflows/childcare-invoices.toml",
        diff: [L(" ", "[[step]]  # 4 · schedule"), L(" ", "kind  = \"reminder\""), L("-", "at    = \"due - 2d 18:00\""), e.choice === "all" ? L("+", "at    = \"due - 4d 18:00\"") : L("+", "at    = { after_school = \"due - 4d 18:00\", other = \"due - 2d 18:00\" }"), L(" ", "topic = \"budget\"")],
        tests, effect: s.paid ? "none open; the next invoice will use it." : "after-school care · November — reminder moves from Tue 8 Dec to Sun 6 Dec.",
        permission_delta: [], grant_label: null, irreversible: false,
      };
    } else {
      const del = e.choice === "delete";
      out.proposal = {
        classification: "new_permission", banner_title: "New permission",
        banner_text: del ? "Budget has never removed mail. Activating lets it permanently delete Régie confirmations in the Family mailbox. This can’t be undone." : "Budget has never removed mail. Activating lets it move Régie confirmations to Trash in the Family mailbox, recoverable for 30 days.",
        from_version: curV, to_version: nextV, file: "workflows/childcare-invoices.toml",
        diff: [L(" ", "[[step]]  # 7 · call"), L(" ", "workflow = \"match-receipt\""), L("+", ""), L("+", "[[step]]  # 8 · act"), L("+", `action    = "${del ? "mail.delete" : "mail.move_to_trash"}"`), L("+", "when      = 'receipt.saved_to == \"Documents/School\"'"), L("+", "only_from = \"regie-periscolaire@montreuil.example\""), L(" ", ""), L(" ", "[permissions]"), L(" ", "mail.read  = { mailbox = \"family\", from = \"regie-periscolaire@…\" }"), L("+", `${del ? "mail.delete" : "mail.trash "} = { mailbox = "family", from = "regie-periscolaire@…"${del ? "" : ", recoverable_days = 30"} }`)],
        tests: [
          { name: "Receipt saved, confirmation from the Régie", result: del ? "confirmation deleted" : "confirmation moved to Trash", pass: true },
          { name: "Receipt not saved yet", result: "mail kept", pass: true },
          { name: "Receipt waiting for your answer (ambiguous)", result: "mail kept until you answer", pass: true },
          { name: "Mail from another sender", result: "untouched", pass: true },
        ],
        effect: "no mail is touched now; it applies from the next receipt.",
        permission_delta: [del ? "mail.delete · Family mailbox · Régie only" : "mail.trash · Family mailbox · Régie only · recoverable 30 days"],
        grant_label: del ? "Allow Budget to permanently delete Régie confirmation mail" : "Allow Budget to move Régie confirmation mail to Trash",
        irreversible: del,
      };
    }
  }
  return out;
}

// ---------- team, channels, conversations, ask ----------

export function personas(s: State, I: Record<string, WorkItem>): Persona[] {
  const open = (k: PersonaId) => Object.values(I).filter((x) => x.persona === k && x.group !== "done").length;
  const rows: [PersonaId, string, string, string, string[], string[], string[]][] = [
    ["coord", "Coordinator", "General", "Your default contact. Routes what you ask, writes the morning digest, and edits workflows with you, always as a diff.", ["Read all work and the timeline", "Draft workflow changes", "Post in General"], ["Activating any workflow change", "Anything another persona owns"], ["Morning digest", "School portal", "School calendar (draft)"]],
    ["budget", "Budget", "Budget", "Bills, receipts and renewals.", ["Read bills in the Family mailbox", "Create bill items and reminders", "Send drafts you approved"].concat(s.delRule ? [s.delRule === "trash" ? "Move Régie confirmations to Trash" : "Delete Régie confirmations"] : []), ["Ambiguous receipts", "Anything that moves money: it never pays"], ["Childcare invoices", "Meter readings (paused)"]],
    ["ops", "Ops", "Tech", "Home tech: the NAS, backups and services.", ["Check health and logs", "Restart services", "Open and close incidents"], ["Deleting files", "Changing configuration"], ["Home services monitor", "Nightly backup check"]],
    ["shop", "Shopper", "Shopping", "Watches prices you ask about.", ["Read prices on listed shops", "Suggest offers, with an expiry"], ["Any purchase or account: it only suggests"], ["Price watch"]],
  ];
  return rows.map(([id, name, topic, role, can, asks, wfs]) => ({ id, name, topic, role, without_asking: can, asks_first: asks, workflows: wfs, open_items: open(id) }));
}

export const ROUTES: Route[] = [
  { topic: "General", persona: "coord", gets: "The morning digest and what you ask there. No proactive questions from other personas." },
  { topic: "Budget", persona: "budget", gets: "New bills, reminders, receipt questions." },
  { topic: "Tech", persona: "ops", gets: "Incidents and repair approvals." },
  { topic: "Shopping", persona: "shop", gets: "Offers from your watches, with their expiry." },
];

export function routed(s: State): Routed[] {
  const off = offerState(s);
  const R: Routed[] = [
    { id: "r-digest", at: at(1, "07:30"), persona: "coord", topic: "General", text: "Morning digest", state: "sent", live: false },
    { id: "r-offer", at: at(1, "08:00"), persona: "shop", topic: "Shopping", text: "Suggestion: Kestrel 20 at €229", state: off === "active" ? "open · until Thu 3 Dec" : off === "expired" ? "expired on its own" : "hidden by you", live: off === "active" },
    {
      id: "r-repair", at: at(1, "09:14"), persona: "ops", topic: "Tech", text: "Approval: remove a lock file, restart photo-sync",
      state: s.incident === "open" ? "waiting for you · web or Telegram" : s.incident === "recovered" && s.incWithdrawn ? "withdrawn · recovered without intervention" : s.incident === "approved" ? `approved ${surf(s.incVia)}` : `not now ${surf(s.incVia)}`,
      live: s.incident === "open",
    },
  ];
  if (s.receipt === "ambiguous" && s.receiptAt) R.push({ id: "r-rcpt", at: s.receiptAt, persona: "budget", topic: "Budget", text: "Question: which payment is R-1207 for?", state: s.rAns ? `answered ${surf(s.rVia)}` : "waiting for you · web or Telegram", live: !s.rAns });
  return R.reverse();
}

export function conversations(s: State): Conversation[] {
  const C: Conversation[] = [
    { id: "c-week", persona: "coord", topic: "General", at: at(1, "08:41"), title: "“What’s left for me this week?”", link_label: "Answered from Work, live", target: { kind: "ask" } },
    { id: "c-bike", persona: "shop", topic: "Shopping", at: "2026-11-18T19:02:00+01:00", title: "“Watch the Kestrel 20 for Léo, under 260”", link_label: "Created the watch: Kestrel 20 kids’ bike", target: { kind: "item", id: "bike" } },
    { id: "c-ins", persona: "budget", topic: "Budget", at: "2026-11-25T20:30:00+01:00", title: "“Compare car insurance before the renewal”", link_label: "Created: Car insurance renewal", target: { kind: "item", id: "ins" } },
  ];
  if (s.earlier && s.earlierAt) C.unshift({ id: "c-earlier", persona: "coord", topic: "Web · Studio", at: s.earlierAt, title: "“Remind me two days earlier”", link_label: "Changed: Childcare invoices", target: { kind: "workflow", id: "childcare" } });
  if (s.delRule && s.delAt) C.unshift({ id: "c-delete", persona: "coord", topic: "Web · Studio", at: s.delAt, title: "“Delete confirmation emails after keeping the receipt”", link_label: "New permission: Childcare invoices", target: { kind: "workflow", id: "childcare" } });
  return C;
}

export function askThread(s: State, I: Record<string, WorkItem>): AskMessage[] {
  const sum = todaySummary(s, I);
  const off = offerState(s);
  const tail = `The team is handling ${sum.team_count} more. ${off === "active" ? "The bike offer runs until Thursday, if you want it. " : ""}${sum.bad_sources ? "I couldn’t check the school portal since Monday evening." : "Every source was checked."}`;
  const msgs: AskMessage[] = [
    { id: "q1", actor: YOU, at: at(1, "08:41"), text: "What’s left for me this week?" },
    { id: "a1", actor: P("coord"), at: at(1, "08:41"), text: "", embed: "needs_you", tail },
  ];
  s.asks.forEach((q, i) => {
    msgs.push({ id: `q${i + 2}`, actor: YOU, at: q.at, text: q.text });
    msgs.push({ id: `a${i + 2}`, actor: P("coord"), at: q.at, text: "In this preview I answer from Work only. Here is what is yours right now:", embed: "needs_you", tail });
  });
  return msgs;
}
