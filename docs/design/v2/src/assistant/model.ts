// The assistant's simulated world: one state, the commands that change it, and what each screen derives from it.
// Ported from docs/design/Personal Assistant.dc.html, with handlers replaced by plain commands.

export type Who = "coord" | "budget" | "ops" | "shop" | "you" | "mail" | "mon" | "ext" | "none"
export const WHO: Record<Who, { name: string; color: string; topic?: string }> = {
  coord: { name: "Coordinator", color: "var(--nav)", topic: "General" },
  budget: { name: "Budget", color: "var(--lux)", topic: "Budget" },
  ops: { name: "Ops", color: "var(--vig)", topic: "Tech" },
  shop: { name: "Shopper", color: "var(--car)", topic: "Shopping" },
  you: { name: "You", color: "var(--foreground)" },
  mail: { name: "Family mailbox", color: "var(--muted-foreground)" },
  mon: { name: "Home services monitor", color: "var(--muted-foreground)" },
  ext: { name: "Assurmut", color: "var(--muted-foreground)" },
  none: { name: "Nobody — done", color: "var(--wn-gr)" },
}
export type Icon = "check" | "x" | "clock" | "alert" | "q" | "info" | "receipt" | "tag" | "server" | "mail" | "cal" | "doc" | "flow" | "send" | "bell" | "shield" | "refresh" | "msg" | "undo" | "plus" | "call" | "wait" | "list" | "diamond" | "bolt"
export type Via = "web" | "telegram"
type Receipt = "clear" | "ambiguous" | null
type RAns = "after" | "canteen" | "neither"
export const RLAB: Record<RAns, string> = { after: "After-school care · November", canteen: "School canteen · November", neither: "Neither (filed in Documents only)" }

export type Ack = { text?: string; sub?: string; undo?: boolean; tone?: "muted" }
export type Edit = { scn: "earlier" | "delete"; step: 1 | 2 | 3; choice: string | null; grant: boolean; v?: number }
export type Event = { t: string; day: number; who: Who; icon: Icon; text: string; item?: string; routine?: boolean; kind?: string }

export type State = {
  day: 1 | 4; tick: number; log: Event[]
  paid: boolean; paidVia: Via | null; paidAt: string | null; paidDay: string | null
  receipt: Receipt; receiptAt: string | null; rAns: RAns | null; rVia: Via | null; rAt: string | null
  offer: "active" | "dismissed"
  incident: "open" | "approved" | "declined" | "recovered"; incVia: Via | null; incAt: string | null
  entOk: boolean; entAt: string | null
  swimDone: boolean
  earlier: boolean; earlierScope: string; earlierAt: string | null; earlierMoved: boolean
  delRule: "trash" | "delete" | null; delAt: string | null
  edit: Edit | null
  ack: Record<string, Ack>
  note: { id: number; text: string } | null
}

export const INIT: State = {
  day: 1, tick: 0, log: [],
  paid: false, paidVia: null, paidAt: null, paidDay: null,
  receipt: null, receiptAt: null, rAns: null, rVia: null, rAt: null,
  offer: "active",
  incident: "open", incVia: null, incAt: null,
  entOk: false, entAt: null,
  swimDone: false,
  earlier: false, earlierScope: "all", earlierAt: null, earlierMoved: false, delRule: null, delAt: null,
  edit: null, ack: {}, note: null,
}

const BASE_EVENTS: Event[] = [
  { t: "03:12", day: 1, who: "mon", icon: "alert", item: "photo", text: "photo-sync failed two health checks. Incident opened for Ops." },
  { t: "03:30", day: 1, who: "ops", icon: "check", routine: true, text: "Nightly backup check: 3 of 3 snapshots verified." },
  { t: "07:00", day: 1, who: "coord", icon: "q", text: "School portal: couldn’t sign in. Retrying every hour." },
  { t: "07:30", day: 1, who: "coord", icon: "send", routine: true, text: "Morning digest sent to Telegram › General." },
  { t: "08:00", day: 1, who: "shop", icon: "tag", item: "bike", text: "Price check: Kestrel 20 at €229, Cycles Martin. Suggested until Thu." },
  { t: "08:58", day: 1, who: "mail", icon: "mail", routine: true, text: "Family mailbox checked: nothing new." },
  { t: "09:14", day: 1, who: "ops", icon: "server", item: "photo", text: "Ops asked you to approve a repair, in Telegram › Tech." },
]

export type Cmd =
  | { type: "markPaid"; via: Via } | { type: "undoPaid" }
  | { type: "receipt"; kind: "clear" | "ambiguous" } | { type: "answerReceipt"; c: RAns; via: Via }
  | { type: "openOffer" } | { type: "hideOffer"; via: Via } | { type: "undoOffer" }
  | { type: "advance" } | { type: "recover" } | { type: "approve"; via: Via } | { type: "decline"; via: Via }
  | { type: "reconnect" } | { type: "signSwim" }
  | { type: "startEdit"; scn: Edit["scn"] } | { type: "chooseEdit"; c: string } | { type: "toggleGrant" }
  | { type: "activate" } | { type: "discardEdit" } | { type: "revert" }
  | { type: "say"; text: string } | { type: "ackGone"; id: string } | { type: "reset" }

export const stamp = (s: State) => {
  const m = (s.day === 1 ? 560 : 485) + s.tick * 3
  return (s.day === 1 ? "" : "Fri ") + `${String(Math.floor(m / 60)).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`
}
export const dayShort = (s: State) => (s.day === 1 ? "Tue 1 Dec" : "Fri 4 Dec")
const via = (v: Via | null, web = "on the web", tg = "in Telegram") => (v === "telegram" ? tg : web)

function step(s: State, patch: (t: string) => Partial<State>, ...events: Omit<Event, "t" | "day">[]): State {
  const t = stamp(s)
  return { ...s, ...patch(t), tick: s.tick + 1, log: [...s.log, ...events.map((e) => ({ t, day: s.day, ...e }))] }
}
const ack = (s: State, id: string, a: Ack) => ({ ...s.ack, [id]: a })
const drop = (s: State, id: string) => { const a = { ...s.ack }; delete a[id]; return a }
const say = (s: State, text: string): State => ({ ...s, note: { id: Date.now(), text } })

export function reduce(s: State, c: Cmd): State {
  switch (c.type) {
    case "markPaid":
      if (s.paid) return s
      return step(s, (t) => ({
        paid: true, paidVia: c.via, paidAt: t, paidDay: dayShort(s),
        ack: ack(s, "pay", { text: `Marked paid${c.via === "telegram" ? " in Telegram" : ""}`, sub: c.via === "telegram" ? "Closed here too. Budget cancelled the reminder." : "Budget cancelled the reminder and said so in Telegram › Budget.", undo: true }),
      }), { who: "you", icon: "check", item: "inv-nov", kind: "paid", text: `You marked after-school care · November paid${c.via === "telegram" ? " in Telegram" : ""}. Budget cancelled the reminder.` })
    case "undoPaid":
      if (!s.paid || s.receipt) return s
      return { ...s, paid: false, paidVia: null, paidAt: null, paidDay: null, ack: drop(s, "pay"), log: s.log.filter((l) => l.kind !== "paid") }
    case "receipt":
      if (s.receipt) return s
      if (!s.paid) return say(s, "In this simulation the receipt follows the payment: mark the invoice paid first.")
      return say(step(s, (t) => ({ receipt: c.kind, receiptAt: t }), c.kind === "clear"
        ? { who: "budget", icon: "receipt", item: "inv-nov", text: "Receipt R-1207 arrived. Budget attached it to after-school care · November; the item stays done." }
        : { who: "budget", icon: "q", item: "inv-nov", text: "Receipt R-1207 arrived and matches two payments. Budget asked you once, here and in Telegram › Budget." }),
      c.kind === "clear" ? "Receipt attached to a done item, without reopening it." : "Budget has one question about a receipt.")
    case "answerReceipt":
      if (s.rAns || s.receipt !== "ambiguous") return s
      return step(s, (t) => ({
        rAns: c.c, rVia: c.via, rAt: t,
        ack: ack(s, "rcpt", { text: `Answered${c.via === "telegram" ? " in Telegram" : ""}: ${RLAB[c.c]}`, sub: c.via === "telegram" ? "Closed here too. One answer, both places." : "Telegram › Budget now shows the same answer." }),
      }), { who: "you", icon: "check", item: c.c === "canteen" ? "canteen-nov" : "inv-nov", text: `You answered ${via(c.via)}: ${RLAB[c.c]}. Both surfaces show the same answer.` })
    case "openOffer":
      return say(s, "Would open cyclesmartin.example in a new tab (simulated).")
    case "hideOffer":
      if (s.offer !== "active" || s.day >= 4) return s
      return step(s, () => ({ offer: "dismissed", ack: ack(s, "offer", { undo: true }) }),
        { who: "you", icon: "x", item: "bike", routine: true, kind: "hide", text: `You hid the Kestrel 20 offer${c.via === "telegram" ? " in Telegram" : ""}. The watch continues.` })
    case "undoOffer":
      if (s.offer !== "dismissed" || s.day >= 4) return s
      return { ...s, offer: "active", ack: drop(s, "offer"), log: s.log.filter((l) => l.kind !== "hide") }
    case "advance": {
      if (s.day >= 4) return s
      const add: Event[] = []
      if (s.incident === "recovered" || s.incident === "approved") add.push({ t: "Wed 09:41", day: 4, who: "ops", icon: "check", item: "photo", text: "photo-sync healthy for 24 h. Ops closed the incident." })
      if (!s.swimDone) add.push({ t: "Thu 17:40", day: 4, who: "coord", icon: "doc", item: "swim", text: "Léa’s swimming form is ready for your signature." })
      if (s.offer === "active") add.push({ t: "Thu 23:59", day: 4, who: "shop", icon: "clock", item: "bike", routine: true, text: "The Cycles Martin offer ended. The suggestion left Today on its own; the watch continues." })
      add.push({ t: "Fri 03:30", day: 4, who: "ops", icon: "check", routine: true, text: "Nightly backup check: 3 of 3 snapshots verified." })
      add.push({ t: "Fri 07:30", day: 4, who: "coord", icon: "send", routine: true, text: "Morning digest sent to Telegram › General." })
      add.push({ t: "Fri 08:00", day: 4, who: "shop", icon: "tag", item: "bike", routine: true, text: "Price check: best is €279 at Vélo Centre. Nothing under €260." })
      return say({ ...s, day: 4, tick: 0, log: [...s.log, ...add] }, "Now Friday 4 December, 08:05. The offer expired and left Today; the watch continues.")
    }
    case "recover":
      if (s.incident !== "open" && s.incident !== "declined") return s
      return say(step(s, (t) => ({
        incident: "recovered", incAt: t,
        ack: s.incident === "open" ? ack(s, "repair", { text: "Withdrawn — recovered without intervention", sub: "photo-sync came back on its own. Nothing to approve; Telegram › Tech says the same.", tone: "muted" }) : s.ack,
      }), { who: "ops", icon: "check", item: "photo", text: "photo-sync recovered on its own. Ops withdrew the repair request and is watching it." }),
      "Recovered without intervention. The approval request is withdrawn.")
    case "approve":
      if (s.incident !== "open") return s
      return step(s, (t) => ({
        incident: "approved", incVia: c.via, incAt: t,
        ack: ack(s, "repair", { text: `Approved${c.via === "telegram" ? " in Telegram" : ""}`, sub: "Ops removed the lock and restarted photo-sync. The first sync passed." }),
      }), { who: "ops", icon: "server", item: "photo", text: `You approved the repair${c.via === "telegram" ? " in Telegram" : ""}. Ops removed the lock and restarted photo-sync; the first sync passed.` })
    case "decline":
      if (s.incident !== "open") return s
      return step(s, (t) => ({
        incident: "declined", incVia: c.via, incAt: t,
        ack: ack(s, "repair", { text: `Not now${c.via === "telegram" ? " (answered in Telegram)" : ""}`, sub: "Ops keeps watching and asks again at 18:00 if photo-sync hasn’t come back.", tone: "muted" }),
      }), { who: "you", icon: "x", item: "photo", text: `You said not now${c.via === "telegram" ? " in Telegram" : ""}. Ops will ask again at 18:00 if photo-sync hasn’t recovered.` })
    case "reconnect":
      if (s.entOk) return s
      return step(s, (t) => ({ entOk: true, entAt: t, ack: ack(s, "ent", {}) }), { who: "coord", icon: "refresh", text: "School portal reconnected and checked: nothing new since Mon 18:04." })
    case "signSwim":
      if (s.swimDone) return s
      return step(s, () => ({ swimDone: true, ack: ack(s, "swim", { text: "Signed and sent", sub: "The Coordinator sent it to the club with the payment link. Item done." }) }),
        { who: "you", icon: "check", item: "swim", text: "You signed Léa’s swimming form. The Coordinator sent it to the club." })
    case "startEdit":
      if ((c.scn === "earlier" && s.earlier) || (c.scn === "delete" && s.delRule)) return s
      return { ...s, edit: { scn: c.scn, step: 1, choice: null, grant: false } }
    case "chooseEdit":
      return s.edit ? { ...s, edit: { ...s.edit, step: 2, choice: c.c } } : s
    case "toggleGrant":
      return s.edit ? { ...s, edit: { ...s.edit, grant: !s.edit.grant } } : s
    case "discardEdit":
      return { ...s, edit: null }
    case "activate": {
      const e = s.edit
      if (!e || e.step !== 2 || (e.scn === "delete" && !e.grant)) return s
      const v = 4 + (s.earlier ? 1 : 0) + (s.delRule ? 1 : 0)
      const events: Omit<Event, "t" | "day">[] = [{ who: "coord", icon: "flow", text: `Childcare invoices v${v} is active: ${e.scn === "earlier" ? "reminders 4 days before the due date." : `Régie confirmations ${e.choice === "trash" ? "go to Trash" : "are deleted"} once the receipt is saved.`}` }]
      if (e.scn === "earlier" && !s.paid) events.push({ who: "budget", icon: "bell", item: "inv-nov", text: "Moved the November reminder from Tue 8 Dec to Sun 6 Dec." })
      return say(step(s, (t) => e.scn === "earlier"
        ? { earlier: true, earlierScope: e.choice ?? "all", earlierAt: t, earlierMoved: !s.paid, edit: { ...e, step: 3, v } }
        : { delRule: e.choice as "trash" | "delete", delAt: t, edit: { ...e, step: 3, v } }, ...events), `Childcare invoices v${v} is active.`)
    }
    case "revert": {
      const e = s.edit
      if (!e) return s
      return say(step(s, () => e.scn === "earlier" ? { earlier: false, earlierAt: null, earlierMoved: false, edit: null } : { delRule: null, delAt: null, edit: null },
        { who: "you", icon: "undo", text: "You reverted the last change to Childcare invoices." }), "Reverted to the previous version.")
    }
    case "say":
      return say(s, c.text)
    case "ackGone": {
      const a = drop(s, c.id)
      return { ...s, ack: a }
    }
    case "reset":
      return say({ ...INIT }, "Back to Tuesday 1 December, 09:20.")
  }
}

/* ---------------- derived: work items ---------------- */

export type Go = { screen: "studio"; wf: string; tab?: "workflow" | "flow" | "runs" } | { screen: "detail"; item: string }
export type Action = { label: string; cmd?: Cmd; variant?: "default" | "outline" | "ghost"; confirm?: string }
export type Evidence = { icon: Icon; title: string; sub: string; go?: Go; goLabel?: string }
export type Handoff = { t: string; who: Who; text: string }
export type Group = "you" | "team" | "outside" | "watching" | "done"
export type Item = {
  id: string; icon: Icon; title: string; domain: string; owner: Who; wf: string | null; created: string
  group: Group; status: string; tone: "accent" | "ok" | "neutral"; next: Who; nextLabel: string
  waiting: string; why: string; due: string; short: string
  factsTitle: string; facts: [string, string][]; evidence: Evidence[]; handoffs: Handoff[]; actions: Action[]
  qId?: string
  watch?: { offer: "active" | "hidden" | "expired"; hist: { d: string; p: number }[]; target: number }
  incident?: { checks: { ok: boolean | null; text: string; sub: string; t: string }[]; proposal: boolean; outcome?: { title: string; text: string; tone: "ok" | "muted"; checks: string[] } }
}

// Owner-only sentences: what an agent would be asked to confirm, written from state.
export const CONFIRM = {
  pay: "Marks the November after-school invoice (€148.60) as paid, which cancels its reminder",
  receipt: "Files receipt R-1207 against one of your November payments",
  approve: "Lets Ops delete /data/.sync.lock on the NAS and restart photo-sync",
  sign: "Says you signed Léa’s swimming form, so the Coordinator sends it to the club",
  grant: "Grants a workflow a permission it never had",
}

export function items(s: State): Record<string, Item> {
  const I: Record<string, Item> = {}
  const rem = s.earlier ? "Sun 6 Dec" : "Tue 8 Dec"
  const amb = s.receipt === "ambiguous"
  const toRuns: Go = { screen: "studio", wf: "childcare", tab: "runs" }
  {
    let rec = "None yet"; let recState: "none" | "att" | "q" = "none"
    if (s.receipt === "clear") { rec = `R-1207 · attached ${s.receiptAt}`; recState = "att" }
    if (amb && !s.rAns) { rec = "R-1207 may be this one · waiting for your answer"; recState = "q" }
    if (amb && s.rAns === "after") { rec = "R-1207 · attached after your answer"; recState = "att" }
    if (amb && s.rAns && s.rAns !== "after") rec = `None yet (R-1207 went ${s.rAns === "canteen" ? "to the canteen bill" : "to Documents only"})`
    const base = { id: "inv-nov", icon: "receipt" as Icon, title: "After-school care · November", domain: "Budget", owner: "budget" as Who, wf: "childcare", created: "Created Fri 28 Nov from an invoice mail", qId: "rcpt" }
    const state = !s.paid
      ? { group: "you" as Group, status: "Your move · due Thu 10 Dec", tone: "accent" as const, next: "you" as Who, nextLabel: "You", waiting: "Your payment of €148.60, by Thu 10 Dec", why: "You pay school bills yourself. Budget reads them and reminds you; it never pays.", due: "Thu 10 Dec", short: "Pay €148.60 by Thu 10 Dec" }
      : recState === "q"
        ? { group: "done" as Group, status: "Done · 1 question", tone: "accent" as const, next: "you" as Who, nextLabel: "You (one question)", waiting: "Which payment receipt R-1207 belongs to", why: "Two November payments match €148.60 and the receipt has no invoice number. The item stays done whatever you answer.", due: `Paid ${s.paidDay}`, short: "Receipt question" }
        : { group: "done" as Group, status: recState === "att" ? "Done · receipt filed" : "Done · paid", tone: "ok" as const, next: "none" as Who, nextLabel: "Nobody — done", waiting: recState === "att" ? "Nothing" : "Nothing. If a receipt comes, it attaches here.", why: recState === "att" ? `Paid ${s.paidDay} and the receipt is filed.` : `Paid ${s.paidDay}. The reminder was cancelled; a late receipt won’t reopen this item.`, due: `Paid ${s.paidDay}`, short: "Paid" }
    const evidence: Evidence[] = [
      { icon: "mail", title: "Invoice mail · Fri 28 Nov, 18:21", sub: "“Facture accueil périscolaire — novembre 2026” · Family mailbox" },
      { icon: "doc", title: "facture-FAC-2611-0412.pdf", sub: "Amount and due date read by classify-mail" },
    ]
    if (recState !== "none") evidence.push({ icon: "receipt", title: "recu-R-1207.pdf", sub: recState === "att" ? "Receipt · €148.60 · “Règlement reçu le 01/12/2026”" : "Candidate receipt · €148.60 · no invoice number" })
    evidence.push({ icon: "flow", title: "Run #41 · Childcare invoices", sub: "The execution that created this item", go: toRuns, goLabel: "Open the run" })
    const h: Handoff[] = [
      { t: "Fri 28 Nov 18:21", who: "mail", text: "Invoice mail arrived from the Régie périscolaire." },
      { t: "18:22", who: "budget", text: "Recognised an after-school invoice and created this item. Next move: you." },
      { t: "18:23", who: "budget", text: "Scheduled a reminder for Tue 8 Dec, 18:00, in Telegram › Budget." },
    ]
    if (s.earlier && s.earlierMoved) h.push({ t: s.earlierAt!, who: "coord", text: "Workflow v4 moved the reminder to Sun 6 Dec, 18:00." })
    if (s.paid) h.push({ t: s.paidAt!, who: "you", text: `Marked it paid ${via(s.paidVia)}. Budget cancelled the reminder. Item done.` })
    if (s.receipt) h.push({ t: s.receiptAt!, who: "mail", text: "Receipt R-1207 arrived." })
    if (s.receipt === "clear") h.push({ t: s.receiptAt!, who: "budget", text: "Attached it here. The item stays done." })
    if (amb) h.push({ t: s.receiptAt!, who: "budget", text: "Two payments match. Asked you once, here and in Telegram › Budget." })
    if (amb && s.rAns) h.push({ t: s.rAt!, who: "you", text: `Answered ${via(s.rVia)}: ${RLAB[s.rAns]}.${s.rAns === "after" ? " Attached here." : ""}` })
    I[base.id] = {
      ...base, ...state, factsTitle: "Bill",
      facts: [["Amount", "€148.60"], ["Payee", "Régie périscolaire, Ville de Montreuil"], ["Reference", "FAC-2611-0412"], ["Due", "Thu 10 Dec"],
        ["Paid", s.paid ? `${s.paidDay} · marked ${via(s.paidVia)}` : "Not yet"],
        ["Reminder", s.paid ? "Cancelled when you marked it paid" : `${rem}, 18:00 · Telegram › Budget${s.earlier ? " (moved by v4)" : ""}`],
        ["Receipt", rec]],
      evidence, handoffs: h,
      actions: !s.paid ? [{ label: "Mark paid", cmd: { type: "markPaid", via: "web" }, confirm: CONFIRM.pay }] : !s.receipt ? [{ label: "Undo “paid”", cmd: { type: "undoPaid" }, variant: "ghost" }] : [],
    }
  }
  {
    const got = amb && s.rAns === "canteen"
    const q = amb && !s.rAns
    I["canteen-nov"] = {
      id: "canteen-nov", icon: "receipt", title: "School canteen · November", domain: "Budget", owner: "budget", wf: "childcare", created: "Created Thu 26 Nov from an invoice mail", qId: "rcpt",
      group: "done", status: q ? "Done · 1 question" : got ? "Done · receipt filed" : "Done · paid", tone: q ? "accent" : "ok", next: q ? "you" : "none", nextLabel: q ? "You (one question)" : "Nobody — done",
      waiting: q ? "Which payment receipt R-1207 belongs to" : "Nothing", why: "Paid Sun 29 Nov by card, before any reminder.", due: "Paid Sun 29 Nov", short: "Paid",
      factsTitle: "Bill",
      facts: [["Amount", "€148.60"], ["Payee", "Régie périscolaire, Ville de Montreuil"], ["Reference", "FAC-2611-0398"], ["Due", "Mon 7 Dec"], ["Paid", "Sun 29 Nov · card"], ["Reminder", "None (paid before it was due)"], ["Receipt", got ? "R-1207 · attached after your answer" : q ? "R-1207 may be this one · waiting for your answer" : "None yet"]],
      evidence: [{ icon: "mail", title: "Invoice mail · Thu 26 Nov, 09:04", sub: "“Facture restauration scolaire — novembre 2026”" }, { icon: "flow", title: "Run #40 · Childcare invoices", sub: "Completed", go: toRuns, goLabel: "Open the run" }],
      handoffs: [{ t: "Thu 26 Nov 09:05", who: "budget", text: "Created this item from the canteen invoice. Next move: you." }, { t: "Sun 29 Nov 20:12", who: "you", text: "Marked it paid in Telegram. Item done." },
        ...(got ? [{ t: s.rAt!, who: "you" as Who, text: "Answered: receipt R-1207 belongs here. Attached; the item stays done." }] : [])],
      actions: [],
    }
  }
  {
    const st = s.incident; const closed = s.day >= 4 && (st === "recovered" || st === "approved")
    const state = st === "open"
      ? { group: "you" as Group, status: "Needs your approval", tone: "accent" as const, next: "you" as Who, nextLabel: "You (approval)", waiting: "Your OK to delete one stale lock file", why: "Ops diagnosed it under its mandate. Restarting is within that mandate; deleting a file is not.", due: "since 03:12", short: "Approve a repair" }
      : closed
        ? { group: "done" as Group, status: st === "recovered" ? "Closed · recovered on its own" : "Closed · repaired", tone: "ok" as const, next: "none" as Who, nextLabel: "Nobody — done", waiting: "Nothing", why: "Healthy for 24 h, so Ops closed it on Wed 09:41.", due: "Closed Wed", short: "Closed" }
        : st === "declined"
          ? { group: "team" as Group, status: "Ops watching", tone: "neutral" as const, next: "ops" as Who, nextLabel: "Ops", waiting: "Recovery on its own, or your answer when Ops asks again at 18:00", why: "You said not now to the repair.", due: "since 03:12", short: "Left as is for now · asks again at 18:00" }
          : { group: "team" as Group, status: st === "recovered" ? "Recovered · watching" : "Repaired · watching", tone: "ok" as const, next: "ops" as Who, nextLabel: "Ops", waiting: "Health checks until Wed 2 Dec, 09:41; then Ops closes the incident", why: st === "recovered" ? "Recovered without intervention. A recovered service stays watched for 24 h." : "Repaired with your approval. A repaired service stays watched for 24 h.", due: "until Wed 09:41", short: st === "recovered" ? "Recovered without intervention · watching until Wed 09:41" : "Repaired with your approval · watching until Wed 09:41" }
    const h: Handoff[] = [
      { t: "Tue 03:12", who: "mon", text: "photo-sync failed two health checks. Opened this incident; next move: Ops." },
      { t: "03:16", who: "ops", text: "Took it under its mandate: checked the NAS, disk, container and logs." },
      { t: "09:14", who: "ops", text: "Found a stale lock. Deleting it is outside the mandate, so asked you in Telegram › Tech." },
    ]
    if (st === "approved") h.push({ t: s.incAt!, who: "you", text: `Approved ${via(s.incVia)}.` }, { t: s.incAt!, who: "ops", text: "Removed the lock, restarted photo-sync. Watching for 24 h." })
    if (st === "declined") h.push({ t: s.incAt!, who: "you", text: `Said not now ${via(s.incVia)}.` })
    if (st === "recovered") h.push({ t: s.incAt!, who: "ops", text: "Saw it recover on its own. Withdrew the request in both places. Watching for 24 h." })
    if (closed) h.push({ t: "Wed 09:41", who: "ops", text: "Healthy for 24 h. Closed the incident." })
    I.photo = {
      id: "photo", icon: "server", title: "Photo backup sync stopped", domain: "Home tech", owner: "ops", wf: "monitor", created: "Opened Tue 03:12 by the Home services monitor", qId: "repair", ...state,
      factsTitle: "Incident",
      facts: [["Service", "photo-sync on the home NAS"], ["Since", "Tue 1 Dec, 03:12"], ["Impact", st === "open" || st === "declined" ? "Phone photos not backed up since 03:12" : "Back to normal; the backlog synced"], ["Detected by", "Home services monitor · every 5 min"], ["Mandate", "Ops may check and restart; asks before deleting files"]],
      evidence: [{ icon: "server", title: "Monitor run #8802 · 03:12", sub: "two failed health checks in a row" }, { icon: "doc", title: "photo-sync.log, last 40 lines", sub: "kept with the incident" }, { icon: "flow", title: "Home services monitor", sub: "The workflow that opened this incident", go: { screen: "studio", wf: "monitor" }, goLabel: "Open the workflow" }],
      handoffs: h, actions: [],
      incident: {
        proposal: st === "open",
        checks: [
          { ok: true, text: "NAS reachable", sub: "ping 2 ms", t: "03:15" },
          { ok: true, text: "Disk space", sub: "41% of 4 TB used", t: "03:15" },
          { ok: false, text: "Container photo-sync", sub: "exited (code 1); restart refused 3 times", t: "03:16" },
          { ok: false, text: "Lock file", sub: "/data/.sync.lock, held by the run that crashed at 03:12", t: "09:12" },
          { ok: null, text: "Last log line", sub: "\"another sync is running (lock held), exiting\"", t: "09:12" },
        ],
        outcome: st === "recovered" ? { title: "Recovered without intervention", text: `photo-sync came back at ${s.incAt}: the NAS index job finished and released the lock. The repair request was withdrawn, so there is nothing to approve.`, tone: "ok", checks: [`health check ${s.incAt}`, "+5 min", "+10 min"] }
          : st === "approved" ? { title: "Repaired with your approval", text: `Ops removed the lock and restarted photo-sync at ${s.incAt}. The first sync uploaded 312 photos.`, tone: "ok", checks: ["first sync passed", "health check +5 min"] }
            : st === "declined" ? { title: "Left as is, for now", text: "You said not now. Ops keeps watching and asks again at 18:00 if photo-sync hasn’t recovered.", tone: "muted", checks: [] } : undefined,
      },
    }
  }
  {
    const off = s.offer === "dismissed" ? "hidden" : s.day >= 4 ? "expired" : "active"
    const hist = [{ d: "24 Nov", p: 289 }, { d: "26 Nov", p: 279 }, { d: "28 Nov", p: 279 }, { d: "30 Nov", p: 269 }, { d: "1 Dec", p: 229 }, ...(s.day >= 4 ? [{ d: "4 Dec", p: 279 }] : [])]
    const h: Handoff[] = [
      { t: "Wed 18 Nov", who: "you", text: "Asked in Telegram › Shopping: “watch the Kestrel 20 for Léo, under 260”." },
      { t: "Wed 18 Nov", who: "shop", text: "Created this watch: 3 shops, every morning, until Sat 19 Dec." },
      { t: "19–30 Nov", who: "shop", text: "12 checks, nothing under the target. Digest only, no message to you." },
      { t: "Tue 08:00", who: "shop", text: "Cycles Martin at €229: suggested until Thu 3 Dec, in Shopping and on Today." },
    ]
    if (off === "hidden") h.push({ t: "", who: "you", text: "Hid the suggestion. The watch continues." })
    if (off === "expired") h.push({ t: "Thu 23:59", who: "shop", text: "The offer ended; the suggestion expired without a reminder. Still watching." })
    const change: Action = { label: "Change target", cmd: { type: "say", text: "Ask Shopper in Telegram › Shopping, or here (simulated)." }, variant: off === "active" ? "ghost" : "outline" }
    I.bike = {
      id: "bike", icon: "tag", title: "Kestrel 20 kids’ bike for Léo", domain: "Shopping", owner: "shop", wf: "bike", created: "Created Wed 18 Nov from your message in Shopping",
      group: "watching", status: "Watching", tone: "neutral", next: "shop", nextLabel: "Shopper", waiting: "A price under €260 at one of 3 shops", why: "You asked on 18 Nov. Shopper suggests; it never buys. Offers expire on their own.", due: "until Sat 19 Dec", short: "Watching for under €260 · next check tomorrow 08:00",
      factsTitle: "Watch",
      facts: [["Item", "Kestrel 20 kids’ bike, blue or green"], ["Target", "Under €260"], ["Shops", "Cycles Martin, Vélo Centre, kestrel.example"], ["Checks", "Every day at 08:00"], ["Until", "Sat 19 Dec (Léo’s birthday)"]],
      evidence: [{ icon: "msg", title: "Your message · Wed 18 Nov", sub: "“watch the Kestrel 20 for Léo, under 260”, in Shopping" }, { icon: "tag", title: "Cycles Martin product page", sub: "checked Tue 08:00 · €229 (was €279)" }, { icon: "flow", title: "Price watch", sub: "Daily check at 08:00", go: { screen: "studio", wf: "bike" }, goLabel: "Open the workflow" }],
      handoffs: h,
      actions: off === "active"
        ? [{ label: "Open offer", cmd: { type: "openOffer" } }, { label: "Not now", cmd: { type: "hideOffer", via: "web" }, variant: "outline" }, change]
        : [change, { label: "Stop watching", cmd: { type: "say", text: "Stopping the watch would move it to Done (simulated)." }, variant: "ghost" }],
      watch: { offer: off, hist, target: 260 },
    }
  }
  {
    const ready = s.day >= 4
    const state = s.swimDone
      ? { group: "done" as Group, status: "Done · sent", tone: "ok" as const, next: "none" as Who, nextLabel: "Nobody — done", waiting: "Nothing", why: "Signed and sent to the club.", due: "Done Fri", short: "Sent" }
      : ready
        ? { group: "you" as Group, status: "Your move · closes Fri 11 Dec", tone: "accent" as const, next: "you" as Who, nextLabel: "You", waiting: "Your signature on the filled form", why: "Only you can sign for Léa. The Coordinator filled it from last year’s form.", due: "Fri 11 Dec", short: "Sign the form" }
        : { group: "team" as Group, status: "Coordinator drafting", tone: "neutral" as const, next: "coord" as Who, nextLabel: "Coordinator", waiting: "Finishing the draft from last year’s form; ready for your signature Thu", why: "Registration closes Fri 11 Dec. You asked on Sun 29 Nov.", due: "ready Thu", short: "Drafting from last year’s form · ready Thu" }
    I.swim = {
      id: "swim", icon: "doc", title: "Léa’s swimming club renewal", domain: "Family", owner: "coord", wf: null, created: "Created Sun 29 Nov from your message in General", ...state,
      factsTitle: "Form",
      facts: [["Club", "AS Montreuil Natation"], ["Closes", "Fri 11 Dec"], ["Fee", "€185 · you pay with the club’s link"], ["Changed fields", ready ? "Group (Dauphins 2), medical certificate date" : "Being checked"]],
      evidence: [{ icon: "doc", title: "renouvellement-natation-2027.pdf", sub: ready ? "Filled, waiting for your signature" : "Draft" }, { icon: "doc", title: "Last year’s form (Documents › Léa)", sub: "Used as the source" }],
      handoffs: [{ t: "Sun 29 Nov", who: "you", text: "Asked in General: “renew Léa’s swimming, same as last year”." }, { t: "Sun 29 Nov", who: "coord", text: "Created this item; found last year’s form in Documents." },
        ...(ready ? [{ t: "Thu 17:40", who: "coord" as Who, text: "Draft ready. Next move: you." }] : []), ...(s.swimDone ? [{ t: "", who: "you" as Who, text: "Signed; the Coordinator sent it to the club." }] : [])],
      actions: ready && !s.swimDone ? [{ label: "Mark signed and sent", cmd: { type: "signSwim" }, confirm: CONFIRM.sign }] : [],
    }
  }
  I.ins = {
    id: "ins", icon: "shield", title: "Car insurance renewal", domain: "Budget", owner: "budget", wf: null, created: "Created Wed 25 Nov from your message in Budget",
    group: "outside", status: "Waiting on Assurmut", tone: "neutral", next: "ext", nextLabel: "Assurmut (insurer)", waiting: s.day >= 4 ? "A renewal quote; Budget chased them this morning" : "A renewal quote, requested Fri 27 Nov", why: "Your policy renews Fri 15 Jan; you want to compare before then.", due: "renews 15 Jan", short: s.day >= 4 ? "Chased Assurmut this morning · waiting for the quote" : "Waiting on Assurmut’s quote · chases Fri 4 Dec",
    factsTitle: "Renewal",
    facts: [["Renews", "Fri 15 Jan 2027"], ["Current", "Assurmut · €612 a year"], ["Asked", "Quote requested Fri 27 Nov, from a draft you approved"], ["Chase", s.day >= 4 ? "Sent Fri 4 Dec, 09:00" : "Fri 4 Dec if nothing arrives"]],
    evidence: [{ icon: "mail", title: "Quote request · Fri 27 Nov", sub: "sent from the Family mailbox" }, { icon: "doc", title: "attestation-2026.pdf", sub: "Current policy" }],
    handoffs: [{ t: "Wed 25 Nov", who: "you", text: "Asked in Budget to compare before the renewal." }, { t: "Fri 27 Nov", who: "budget", text: "Sent the quote request you approved. Next move: Assurmut." }, ...(s.day >= 4 ? [{ t: "Fri 09:00", who: "budget" as Who, text: "No answer after a week: sent the follow-up." }] : [])],
    actions: [],
  }
  I.elec = {
    id: "elec", icon: "receipt", title: "Electricity bill · October", domain: "Budget", owner: "budget", wf: null, created: "Created Tue 10 Nov from an invoice mail",
    group: "done", status: "Done · paid", tone: "ok", next: "none", nextLabel: "Nobody — done", waiting: "Nothing", why: "Paid by direct debit on Tue 24 Nov; receipt filed.", due: "Done 24 Nov", short: "Paid",
    factsTitle: "Bill", facts: [["Amount", "€86.40"], ["Paid", "Tue 24 Nov · direct debit"], ["Receipt", "Filed with the bill"]],
    evidence: [{ icon: "mail", title: "Invoice mail · Tue 10 Nov", sub: "Family mailbox" }],
    handoffs: [{ t: "Tue 10 Nov", who: "budget", text: "Created the item; direct debit, so no reminder." }, { t: "Tue 24 Nov", who: "budget", text: "Saw the debit confirmation. Item done." }], actions: [],
  }
  I.passport = {
    id: "passport", icon: "cal", title: "Passport renewal appointment", domain: "Family", owner: "coord", wf: null, created: "Created Mon 16 Nov",
    group: "done", status: "Done · booked", tone: "ok", next: "none", nextLabel: "Nobody — done", waiting: "Nothing", why: "Booked for Sat 12 Dec, 10:30, at the Mairie.", due: "Done 20 Nov", short: "Booked",
    factsTitle: "Appointment", facts: [["When", "Sat 12 Dec, 10:30"], ["Where", "Mairie de Montreuil"], ["Bring", "Old passport, photo, proof of address"]],
    evidence: [{ icon: "mail", title: "Booking confirmation · Fri 20 Nov", sub: "Family mailbox" }],
    handoffs: [{ t: "Fri 20 Nov", who: "you", text: "Booked it yourself; the Coordinator filed the confirmation." }], actions: [],
  }
  return I
}

/* ---------------- derived: decisions that need the owner ---------------- */

export type Need = {
  id: "pay" | "rcpt" | "repair" | "swim"; open: boolean
  kind: string; who: Who; domain: string; when: string; item: string; title: string; context: string
  evidence: { icon: Icon; text: string; bad?: boolean }[]
  options: { label: string; sub?: string; cmd: Cmd; variant?: "default" | "outline"; confirm?: string }[]
  foot: string; footIcon: Icon
}
export function needs(s: State): Need[] {
  const open = { pay: !s.paid, rcpt: s.receipt === "ambiguous" && !s.rAns, repair: s.incident === "open", swim: s.day >= 4 && !s.swimDone }
  const paidDay = s.paidDay ?? "Tue 1 Dec"
  return [
    { id: "pay", open: open.pay, kind: "Your move", who: "budget", domain: "Budget", when: "due Thu 10 Dec", item: "inv-nov", title: "Pay after-school care · November",
      context: `€148.60 to the Régie périscolaire, by Thu 10 Dec. If it’s still open, Budget reminds you ${s.earlier ? "Sun 6 Dec" : "Tue 8 Dec"} at 18:00.`,
      evidence: [{ icon: "doc", text: "facture-FAC-2611-0412.pdf" }, { icon: "mail", text: "mail of Fri 28 Nov" }],
      options: [{ label: "Mark paid", cmd: { type: "markPaid", via: "web" }, confirm: CONFIRM.pay }], foot: "Marking it paid stops the reminder. A later receipt attaches without reopening it.", footIcon: "bell" },
    { id: "rcpt", open: open.rcpt, kind: "Question", who: "budget", domain: "Budget", when: `asked ${s.receiptAt ?? ""}`, item: "inv-nov", title: "Which payment is receipt R-1207 for?",
      context: `The Régie sent a receipt for €148.60, paid ${paidDay}. It has no invoice number, and two November payments match that amount.`,
      evidence: [{ icon: "receipt", text: "R-1207 · €148.60 · “Règlement reçu le 01/12/2026”" }],
      options: [
        { label: "After-school care · Nov", sub: `paid ${paidDay}, transfer`, cmd: { type: "answerReceipt", c: "after", via: "web" }, variant: "outline", confirm: CONFIRM.receipt },
        { label: "School canteen · Nov", sub: "paid Sun 29 Nov, card", cmd: { type: "answerReceipt", c: "canteen", via: "web" }, variant: "outline", confirm: CONFIRM.receipt },
        { label: "Neither", sub: "file it in Documents only", cmd: { type: "answerReceipt", c: "neither", via: "web" }, variant: "outline", confirm: CONFIRM.receipt },
      ], foot: "Also asked in Telegram › Budget. One answer closes both.", footIcon: "send" },
    { id: "repair", open: open.repair, kind: "Approval", who: "ops", domain: "Home tech", when: "asked 09:14", item: "photo", title: "Remove a stale lock file and restart photo sync?",
      context: "Photo backup stopped at 03:12. The crashed run left a lock that blocks every new run. Restarting is within Ops’ mandate; deleting a file is not.",
      evidence: [{ icon: "check", text: "NAS reachable" }, { icon: "check", text: "disk 41%" }, { icon: "x", text: "container exited (1)", bad: true }, { icon: "x", text: "lock from the 03:12 run", bad: true }],
      options: [{ label: "Approve", cmd: { type: "approve", via: "web" }, confirm: CONFIRM.approve }, { label: "Not now", cmd: { type: "decline", via: "web" }, variant: "outline" }],
      foot: "Also asked in Telegram › Tech. If the service recovers first, this request withdraws itself.", footIcon: "send" },
    { id: "swim", open: open.swim, kind: "Your move", who: "coord", domain: "Family", when: "closes Fri 11 Dec", item: "swim", title: "Sign Léa’s swimming club form",
      context: "The Coordinator filled it from last year’s form. Two fields changed: the group and the medical certificate date.",
      evidence: [{ icon: "doc", text: "renouvellement-natation-2027.pdf" }],
      options: [{ label: "Mark signed and sent", cmd: { type: "signSwim" }, confirm: CONFIRM.sign }], foot: "No reminder before Tue 8 Dec.", footIcon: "bell" },
  ]
}

/* ---------------- derived: sources, timeline ---------------- */

export type Source = { id: string; name: string; ok: boolean; short: string; long?: string }
export function sources(s: State): Source[] {
  const d = s.day >= 4 ? "Fri " : ""
  return [
    { id: "mail", name: "Family mailbox", ok: true, short: `${d}08:58 · nothing new` },
    { id: "portal", name: "School portal", ok: s.entOk, short: s.entOk ? `${s.entAt} · nothing new` : "couldn’t check since Mon 18:04", long: "Sign-in expired. Last successful check Mon 30 Nov, 18:04; every try since 07:00 failed. Messages from school may be waiting." },
    { id: "home", name: "Home services", ok: true, short: `${d}09:14${s.incident === "open" || s.incident === "declined" ? " · photo-sync down" : " · healthy"}` },
    { id: "shops", name: "Shop prices", ok: true, short: `${d}08:00 · 3 shops` },
  ]
}
export const timeline = (s: State) => [...BASE_EVENTS, ...s.log]

/* ---------------- derived: workflows ---------------- */

export type StepKind = "event" | "flow" | "create" | "schedule" | "wait" | "call" | "act" | "record" | "ask"
export type WfStep = { k: StepKind; title: string; sub: string; tag?: string; warn?: boolean; toFlow?: boolean }
export type Workflow = { id: string; name: string; owner: Who; state: "active" | "failing" | "draft" | "paused"; ver: string; trig: string; last: string; can: string[]; never: string[]; graph?: boolean; newCan?: number }
export type Run = { id: string; when: string; title: string; path: string; status: "completed" | "waiting" | "failed" | "passed"; item?: string }

export function workflows(s: State): Workflow[] {
  const v = 3 + (s.earlier ? 1 : 0) + (s.delRule ? 1 : 0)
  const can = ["Read Régie mail in the Family mailbox", "Create bill items", "Schedule reminders", "Post in Budget"]
  if (s.delRule) can.push(s.delRule === "trash" ? "Move Régie confirmations to Trash" : "Delete Régie confirmations")
  const d = s.day >= 4 ? "Fri" : "Today"
  return [
    { id: "childcare", name: "Childcare invoices", owner: "budget", state: "active", ver: `v${v}`, trig: "When the Régie périscolaire emails an invoice or a receipt", last: s.receipt ? `Today ${s.receiptAt} · receipt handled` : "Fri 28 Nov, 18:22 · bill created", can, never: ["Pay", s.delRule === "trash" ? "Delete mail permanently" : s.delRule ? "Touch other senders’ mail" : "Delete or move mail"], graph: true, newCan: s.delRule ? can.length - 1 : -1 },
    { id: "bike", name: "Price watch", owner: "shop", state: "active", ver: "v2", trig: "Every day at 08:00, for each watch you set", last: s.day >= 4 ? "Fri 08:00 · nothing under target" : "Today 08:00 · 1 suggestion", can: ["Read prices on listed shops", "Suggest, with an expiry", "Post in Shopping"], never: ["Buy", "Create accounts"] },
    { id: "monitor", name: "Home services monitor", owner: "ops", state: "active", ver: "v5", trig: "Every 5 min · photo-sync, Nextcloud, Home Assistant", last: s.incident === "open" || s.incident === "declined" ? "Today 09:14 · 1 incident open" : "Today · all healthy", can: ["Read service health and logs", "Restart containers", "Open and close incidents", "Post in Tech"], never: ["Delete files", "Change configuration"] },
    { id: "backup", name: "Nightly backup check", owner: "ops", state: "active", ver: "v2", trig: "Every night at 03:30", last: `${d} 03:30 · OK · activity only, no work item`, can: ["Run restic check (read-only)"], never: ["Prune or delete snapshots"] },
    { id: "digest", name: "Morning digest", owner: "coord", state: "active", ver: "v1", trig: "Every day at 07:30, to Telegram › General", last: `${d} 07:30 · sent`, can: ["Read work items, timeline and source health", "Post in General"], never: ["Ask questions on behalf of another persona"] },
    { id: "portal", name: "School portal messages", owner: "coord", state: s.entOk ? "active" : "failing", ver: "v1", trig: "Every hour, 07:00–21:00", last: s.entOk ? `Today ${s.entAt} · nothing new` : "Failing since 07:00 · sign-in expired · last OK Mon 18:04", can: ["Sign in to the school portal (read-only)", "Create items for forms and trips"], never: ["Reply to teachers"] },
    { id: "calendar", name: "School calendar reminders", owner: "coord", state: "draft", ver: "draft", trig: "Sundays at 18:00, from the school calendar", last: "Not active · 4 of 4 test cases pass", can: ["Read the school calendar (ICS)", "Create items for things to prepare"], never: ["Edit the calendar"] },
    { id: "meters", name: "Meter readings", owner: "budget", state: "paused", ver: "v1", trig: "On the 1st of each month", last: "Paused by you on 12 Nov: “until the move”", can: ["Ask you for a meter photo", "Send the reading to the supplier"], never: ["Change the contract"] },
  ]
}

export function steps(s: State, id: string): WfStep[] {
  const e = s.edit; const prevE = !!e && e.step === 2 && e.scn === "earlier"; const prevD = !!e && e.step === 2 && e.scn === "delete"
  if (id === "childcare") {
    const offAfter = (prevE ? e!.choice : s.earlierScope) === "after"
    const four = prevE || s.earlier
    const st: WfStep[] = [
      { k: "event", title: "On a mail from the Régie", sub: "Family mailbox · from regie-periscolaire@montreuil.example" },
      { k: "flow", title: "Decision flow: classify-mail", sub: "invoice · receipt · reminder · other. One choice, under a second.", toFlow: true },
      { k: "create", title: "If invoice: create a bill item", sub: "Next move: you. Amount, due date and the PDF as evidence." },
      { k: "schedule", title: "Schedule a reminder", sub: `${four ? (offAfter ? "4 days before the due date for after-school care, 2 days for other bills" : "4 days before the due date") : "2 days before the due date"}, 18:00, in Telegram › Budget`, tag: prevE ? "changed in preview" : s.earlier ? "changed in v4" : undefined },
      { k: "wait", title: "Wait for “paid”, or for the due date", sub: "Paid → cancel the reminder and close the item. Due date passes → ask once in Budget." },
      { k: "wait", title: "Wait for the receipt, up to 30 days", sub: "A receipt never reopens a done item." },
      { k: "call", title: "Call workflow: match-receipt", sub: "Attaches the receipt, or asks you once with the candidates." },
    ]
    if (prevD || s.delRule) {
      const del = (prevD ? e!.choice : s.delRule) === "delete"
      st.push({ k: "act", title: del ? "Delete the Régie confirmation mail" : "Move the Régie confirmation mail to Trash", sub: `Only after the receipt PDF is saved in Documents › School. ${del ? "Permanent." : "Recoverable for 30 days."}`, tag: prevD ? "new in preview · new permission" : "new permission, granted", warn: true })
    }
    return st
  }
  const M: Record<string, WfStep[]> = {
    bike: [{ k: "schedule", title: "Every day at 08:00", sub: "For each active watch." }, { k: "act", title: "Read the price at each listed shop", sub: "3 shops for the Kestrel 20." }, { k: "flow", title: "Decision flow: is-good-offer", sub: "under target · near target · not interesting" }, { k: "create", title: "If under target: a suggestion with an expiry", sub: "It expires with the offer, without a reminder. The watch continues." }, { k: "record", title: "Otherwise: a line in the digest", sub: "No message, no task." }],
    monitor: [{ k: "schedule", title: "Every 5 minutes", sub: "photo-sync, Nextcloud, Home Assistant." }, { k: "act", title: "Health check each service", sub: "Read-only." }, { k: "record", title: "Healthy: record the state", sub: "Only changes reach the digest." }, { k: "create", title: "Two failures in a row: open an incident", sub: "Next move: Ops, under its mandate." }, { k: "call", title: "Call workflow: ops-investigate", sub: "Checks, then repairs within the mandate or asks you." }, { k: "wait", title: "Wait for 24 h of health", sub: "Then close the incident. A recovery withdraws open questions." }],
    backup: [{ k: "schedule", title: "Every night at 03:30", sub: "" }, { k: "act", title: "Verify the 3 latest snapshots (restic check)", sub: "Read-only." }, { k: "record", title: "All verified: record an activity", sub: "Shown in the timeline and the digest. No work item." }, { k: "call", title: "A check fails: call workflow open-incident", sub: "The incident goes to Ops." }],
    digest: [{ k: "schedule", title: "Every day at 07:30", sub: "" }, { k: "act", title: "Gather work, activities and source health", sub: "A source that couldn’t be checked is said so, never shown as “nothing new”." }, { k: "act", title: "Post the digest in General", sub: "No questions: those go to the owning topic." }],
    portal: [{ k: "schedule", title: "Every hour, 07:00–21:00", sub: "" }, { k: "act", title: "Sign in and read new messages", sub: s.entOk ? "Signed in." : "Failing: sign-in expired. Source marked “couldn’t check”.", warn: !s.entOk }, { k: "flow", title: "Decision flow: school-message", sub: "form to return · trip · information" }, { k: "create", title: "Form or trip: create an item for you", sub: "With the due date and the attachment." }, { k: "record", title: "Information: a line in the digest", sub: "" }],
    calendar: [{ k: "schedule", title: "Sundays at 18:00", sub: "A calendar-based workflow: no mail involved." }, { k: "act", title: "Read next week from the school calendar (ICS)", sub: "" }, { k: "flow", title: "Decision flow: needs-prep", sub: "bring something · no school · form due · nothing" }, { k: "create", title: "Something to prepare: an item for you, due the day before", sub: "Same work item pattern as bills." }, { k: "record", title: "Otherwise: a line in Monday’s digest", sub: "No task." }],
    meters: [{ k: "schedule", title: "On the 1st of each month", sub: "Paused." }, { k: "ask", title: "Ask you for a meter photo, in Budget", sub: "" }, { k: "act", title: "Send the reading to the supplier", sub: "" }],
  }
  return M[id] ?? []
}

export function runs(s: State, id: string): Run[] {
  if (id === "childcare") {
    const R: Run[] = []
    if (s.receipt) R.push({ id: "#42", when: `Today ${s.receiptAt}`, title: "Receipt mail R-1207", path: s.receipt === "clear" ? "mail › classify-mail = receipt › match-receipt = 1 candidate › attached · completed" : `mail › classify-mail = receipt › match-receipt = 2 candidates › asked you${s.rAns ? ` › answered ${via(s.rVia)} · completed` : " › waiting for your answer"}`, status: s.receipt === "clear" || s.rAns ? "completed" : "waiting", item: "inv-nov" })
    R.push({ id: "#41", when: "Fri 28 Nov 18:22", title: "Invoice mail · after-school, November", path: `mail › classify-mail = invoice › bill created › reminder scheduled${s.paid ? " › marked paid › reminder cancelled · completed" : " › waiting for “paid” or Thu 10 Dec"}`, status: s.paid ? "completed" : "waiting", item: "inv-nov" })
    R.push({ id: "#40", when: "Thu 26 Nov 09:05", title: "Invoice mail · canteen, November", path: "mail › classify-mail = invoice › bill created › marked paid Sun 29 Nov · completed", status: "completed", item: "canteen-nov" })
    R.push({ id: "#39", when: "Mon 2 Nov 18:40", title: "Invoice mail · after-school, October", path: "mail › invoice › bill created › reminder sent Thu 5 Nov › paid › receipt attached 12 Nov · completed", status: "completed" })
    return R
  }
  const M: Record<string, Run[]> = {
    bike: [{ id: "#15", when: s.day >= 4 ? "Fri 08:00" : "Tue 08:00", title: "Daily check", path: s.day >= 4 ? "schedule › 3 shops › best €279 › not interesting › digest line" : "schedule › 3 shops › €229 at Cycles Martin › under target › suggestion until Thu 3 Dec", status: "completed", item: "bike" }],
    monitor: [{ id: "#8802", when: "Tue 03:12", title: "Health checks", path: "schedule › photo-sync failed twice › incident opened › ops-investigate", status: s.incident === "open" || s.incident === "declined" ? "waiting" : "completed", item: "photo" }],
    backup: [{ id: "#212", when: "Tue 03:30", title: "Nightly check", path: "schedule › restic check › 3/3 verified › activity recorded (no work item)", status: "completed" }],
    digest: [{ id: "#61", when: "Tue 07:30", title: "Morning digest", path: "schedule › gather › 1 source not checked (said so) › posted in General", status: "completed" }],
    portal: [{ id: "#330", when: s.entOk ? `Today ${s.entAt}` : "Tue 09:00", title: "Hourly check", path: s.entOk ? "schedule › signed in › nothing new" : "schedule › sign-in refused (expired) › source: couldn’t check", status: s.entOk ? "completed" : "failed" }],
    calendar: [{ id: "test", when: "Draft", title: "Test case: week with a museum trip", path: "ICS › needs-prep = bring something › item “Packed lunch for Léa”, due Wed", status: "passed" }],
    meters: [{ id: "#11", when: "Sun 1 Nov", title: "Monthly reading", path: "schedule › asked you › photo › sent · completed", status: "completed" }],
  }
  return M[id] ?? []
}

/* ---------------- derived: Telegram ---------------- */

export type TgMsg = { who: Who; t: string; text: string; buttons?: { label: string; cmd: Cmd; confirm?: string }[]; note?: string }
export type Topic = "general" | "budget" | "tech" | "shopping"
export const TOPICS: { id: Topic; name: string; owner: Who }[] = [
  { id: "general", name: "General", owner: "coord" }, { id: "budget", name: "Budget", owner: "budget" }, { id: "tech", name: "Tech", owner: "ops" }, { id: "shopping", name: "Shopping", owner: "shop" },
]
export function telegram(s: State): Record<Topic, TgMsg[]> {
  const off = s.offer === "dismissed" ? "hidden" : s.day >= 4 ? "expired" : "active"
  const T: Record<Topic, TgMsg[]> = { general: [], budget: [], tech: [], shopping: [] }
  T.general.push({ who: "coord", t: "Tue 07:30", text: "Good morning. Tuesday 1 December.\n• Needs you: pay after-school care, November (€148.60, by Thu 10 Dec).\n• Ops is on photo-sync, which stopped at 03:12.\n• Worth a look until Thu: Kestrel 20 at €229.\n• Couldn’t check: school portal (sign-in expired).\n• Routine: backups verified, 3 of 3." })
  T.general.push({ who: "you", t: "Tue 08:41", text: "What’s left for me this week?" })
  T.general.push({ who: "coord", t: "Tue 08:41", text: "Paying the after-school invoice by Thu 10 Dec. Ops may ask you about photo-sync in Tech. Everything else is handled." })
  if (s.day >= 4) {
    const lines = needs(s).filter((n) => n.open).map((n) => `• Needs you: ${n.title}.`)
    T.general.push({ who: "coord", t: "Fri 07:30", text: `Good morning. Friday 4 December.\n${lines.length ? lines.join("\n") : "• Nothing needs you."}\n${s.entOk ? "" : "• Couldn’t check: school portal (sign-in expired).\n"}• Routine: backups verified; the bike offer ended, still watching.` })
  }
  T.budget.push({ who: "budget", t: "Fri 28 Nov 18:23", text: "New invoice from the Régie: after-school care, November — €148.60, due Thu 10 Dec.\nI’ll remind you Tue 8 Dec at 18:00 if it’s still open.", buttons: !s.paid ? [{ label: "Mark paid", cmd: { type: "markPaid", via: "telegram" }, confirm: CONFIRM.pay }] : [], note: s.paid ? `✓ Paid · marked ${via(s.paidVia, "on the web", "here")}` : undefined })
  if (s.earlier && s.earlierMoved) T.budget.push({ who: "budget", t: s.earlierAt!, text: "Your workflow changed (v4): I’ll remind you Sun 6 Dec instead of Tue 8 Dec." })
  if (s.paid) T.budget.push({ who: "budget", t: s.paidAt!, text: "Reminder cancelled. Nothing left to do on this bill." })
  if (s.receipt === "clear") T.budget.push({ who: "budget", t: s.receiptAt!, text: "Receipt R-1207 (€148.60) filed with after-school care, November. Nothing to do." })
  if (s.receipt === "ambiguous") {
    T.budget.push({ who: "budget", t: s.receiptAt!, text: "A receipt came from the Régie: R-1207, €148.60, paid 1 Dec. It has no invoice number, and two November payments match.\nWhich one is it for?",
      buttons: !s.rAns ? [{ label: "After-school care · Nov", cmd: { type: "answerReceipt", c: "after", via: "telegram" }, confirm: CONFIRM.receipt }, { label: "School canteen · Nov", cmd: { type: "answerReceipt", c: "canteen", via: "telegram" }, confirm: CONFIRM.receipt }, { label: "Neither", cmd: { type: "answerReceipt", c: "neither", via: "telegram" }, confirm: CONFIRM.receipt }] : [],
      note: s.rAns ? `✓ ${RLAB[s.rAns]} — answered ${via(s.rVia, "on the web", "here")}` : undefined })
    if (s.rAns) T.budget.push({ who: "budget", t: s.rAt!, text: s.rAns === "neither" ? "Filed in Documents › School only." : `Filed with ${RLAB[s.rAns]}. The item stays done.` })
  }
  T.tech.push({ who: "ops", t: "Tue 03:16", text: "photo-sync stopped at 03:12 (exit code 1). I’m on it; nothing needed from you yet." })
  const st = s.incident
  T.tech.push({ who: "ops", t: "Tue 09:14", text: "Checked: NAS ✓, disk 41% ✓, container exited ✗, lock left by the 03:12 run ✗.\nI’d like to remove /data/.sync.lock and restart photo-sync. Restarting is mine to do; deleting a file needs your OK.",
    buttons: st === "open" ? [{ label: "Approve", cmd: { type: "approve", via: "telegram" }, confirm: CONFIRM.approve }, { label: "Not now", cmd: { type: "decline", via: "telegram" } }] : [],
    note: st === "recovered" ? `Withdrawn · recovered without intervention at ${s.incAt}` : st === "approved" ? `✓ Approved ${via(s.incVia, "on the web", "here")}` : st === "declined" ? `Not now · answered ${via(s.incVia, "on the web", "here")}` : undefined })
  if (st === "approved") T.tech.push({ who: "ops", t: s.incAt!, text: "Done: lock removed, photo-sync restarted. The first sync passed (312 photos). Watching it for 24 h." })
  if (st === "declined") T.tech.push({ who: "ops", t: s.incAt!, text: "OK, leaving it. I’ll ask again at 18:00 if it hasn’t come back." })
  if (st === "recovered") T.tech.push({ who: "ops", t: s.incAt!, text: "photo-sync came back on its own: the NAS index job finished and released the lock. 3 health checks passed. Nothing to approve any more; watching until Wed 09:41." })
  T.shopping.push({ who: "you", t: "Wed 18 Nov", text: "watch the Kestrel 20 for Léo, under 260" })
  T.shopping.push({ who: "shop", t: "Wed 18 Nov", text: "Watching it at 3 shops every morning until Sat 19 Dec. I’ll only write when there’s an offer under €260." })
  T.shopping.push({ who: "shop", t: "Tue 08:00", text: "Kestrel 20: €229 at Cycles Martin, €31 under your target. The offer ends Thu 3 Dec.",
    buttons: off === "active" ? [{ label: "Open offer", cmd: { type: "openOffer" } }, { label: "Not now", cmd: { type: "hideOffer", via: "telegram" } }] : [],
    note: off === "expired" ? "Offer ended Thu 3 Dec · still watching" : off === "hidden" ? "Hidden · still watching" : undefined })
  return T
}

export const WORST: [string, string][] = [
  ["Facture accueil périscolaire — novembre 2026", "Facture des activités périscolaires et de restauration scolaire — Groupe scolaire Jean-Jaurès élémentaire — novembre 2026"],
  ["facture-FAC-2611-0412.pdf", "Facture_Periscolaire_Novembre_2026_FAC-2026-11-PERI-000412_JEAN-JAURES_ELEMENTAIRE_definitif(1).pdf"],
  ["regie-periscolaire@montreuil.example", "ne-pas-repondre.regie-periscolaire-restauration@services-numeriques.montreuil.example"],
  ["Régie périscolaire, Ville de Montreuil", "Régie municipale des activités périscolaires, de la restauration scolaire et des centres de loisirs, Ville de Montreuil"],
  ["After-school care · November", "After-school care and canteen, Jean-Jaurès elementary · November 2026"],
  ["after-school care · November", "after-school care and canteen, Jean-Jaurès elementary · November 2026"],
  ["FAC-2611-0412", "FAC-2026-11-PERI-000412-JJ-ELEM"],
  ["€148.60", "€1,148.60"],
  ["Léa’s swimming club renewal", "Léa-Mathilde’s registration renewal, AS Montreuil Natation, Dauphins 2 group"],
  ["Sign Léa’s swimming club form", "Sign Léa-Mathilde’s registration renewal for AS Montreuil Natation"],
  ["Kestrel 20 kids’ bike for Léo", "Kestrel 20″ Junior Trail 7-speed hydraulic-disc bike for Léonard-Aurélien"],
  ["Kestrel 20", "Kestrel 20″ Junior Trail 7-speed"],
  ["Cycles Martin", "Cycles Martin & Fils, Atelier Vélo Croix-de-Chavaux"],
  ["Assurmut", "Mutuelle d’Assurance des Instituteurs et Professeurs de France"],
  ["/data/.sync.lock", "/volume1/docker/immich-photo-backup/library/.immich-sync-in-progress.lock"],
  ["Family mailbox", "famille.wisniewska-oberhauser@messagerie-familiale.example"],
  ["School portal", "ENT Île-de-France — Mon école numérique"],
  ["renouvellement-natation-2027.pdf", "AS_Montreuil_Natation_Fiche_Renouvellement_Inscription_2026-2027_Dauphins2.pdf"],
]
