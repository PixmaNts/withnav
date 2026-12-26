// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import type { WorkflowItem } from "./api"
import { WorkflowPause } from "./workflow-pause"
import { parsePausePreview } from "./workflow-pause-api"
import { EngineWorkflows } from "./workflows"

// The owner's pause of a workflow woken only by webhook.wake@1 (crates/assistant/src/web/pause.rs): the page reads a
// preview, the owner acknowledges its risks, and one POST confirms exactly it. An unclear answer is read again with
// GET, never sent again.

// jsdom has no native dialog methods. The browser pilot verifies top layer, focus and Escape.
HTMLDialogElement.prototype.showModal ??= function () { this.open = true }
HTMLDialogElement.prototype.close ??= function () { this.open = false; this.dispatchEvent(new Event("close")) }

const ID = "relance web"
const ENC = encodeURIComponent(ID)
const TOKEN_A = "a".repeat(64)
const TOKEN_B = "b".repeat(64)
const webhookOnly: WorkflowItem = { id: ID, state: "enabled", mode: "parallel", active_version: 1, subscriptions: [{ kind: "webhook.wake", version: 1 }], failure_streak: 0 }

type Preview = Record<string, unknown>
const preview = (action: "pause" | "resume", over: Preview = {}): Preview => ({
  action,
  workflow: { id: ID, state: "enabled", mode: "parallel", active_version: "1" },
  persona: { id: "coordinator", exists: true, state: "enabled" },
  source: { state: "active", generation: "1", target_matches: true, approved: true },
  control: { paused: action === "resume", revision: action === "resume" ? "1" : "0", watermark: "0" },
  counts: { total: 0, legacy_held: 0, queued: 0, started: 0, cancel_requested: 0 },
  limit: 100, complete: true, runs: [], blockers: [], warnings: [{ code: "runtime_checks_apply", runs: null }],
  sentences: action === "pause" ? ["Les nouveaux webhooks sont gardés en file, au plus 100 exécutions non terminées (en file, retenues, en cours et en attente). Au-delà, l’expéditeur reçoit un refus temporaire."] : [],
  clock_once: null, cron_occurrences: [],
  acknowledge: action === "pause" ? "pause_does_not_stop_started_runs" : "resume_may_start_calls_and_costs",
  preview_token: TOKEN_A,
  ...over,
})
const run = (n: number, cls = "queued", version: string | null = "1") => ({ id: `event:${n}:${ID}`, sequence: String(n), version, class: cls, cancel_requested: false, claim_generation: "0" })

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } })
const problem = (status: number, code: string) => new Response(JSON.stringify({ code }), { status, headers: { "content-type": "application/problem+json" } })

type Call = { method: string; path: string; body: string | null; headers: Record<string, string>; cache?: string }
let calls: Call[] = []
let route: (c: Call) => Response | Promise<Response>
beforeEach(() => {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const c: Call = { method: init?.method ?? "GET", path: String(input), body: (init?.body as string) ?? null, headers: (init?.headers ?? {}) as Record<string, string>, cache: init?.cache }
    calls.push(c)
    return route(c)
  }))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

/** A host whose answers are given by state: `pause` and `resume` previews, and an optional POST handler. */
function host(state: { pause?: Preview; resume?: Preview; post?: (c: Call) => Response | Promise<Response> }) {
  route = (c) => {
    if (c.method === "GET" && c.path === `/api/v1/workflows/${ENC}/pause?action=pause`) return json(state.pause ?? preview("pause"))
    if (c.method === "GET" && c.path === `/api/v1/workflows/${ENC}/pause?action=resume`) return json(state.resume ?? preview("resume"))
    if (c.method === "POST" && state.post) return state.post(c)
    return new Response(null, { status: 404 })
  }
  return state
}
const posts = () => calls.filter((c) => c.method === "POST")
const panel = () => document.querySelector<HTMLElement>('[data-section="workflow-pause"]')!
const dialog = () => document.querySelector<HTMLDialogElement>('[data-section="workflow-pause-dialog"]')
const settle = () => act(async () => { for (let i = 0; i < 6; i++) await Promise.resolve() })
const q = (selector: string) => document.querySelector<HTMLElement>(selector)

async function mount(signedOut = () => {}) {
  render(<WorkflowPause workflow={webhookOnly} onSignedOut={signedOut} />)
  await settle()
}
async function open(action: "pause" | "resume") {
  fireEvent.click(q(`[data-action="${action}-open"]`)!)
  await settle()
}
async function acknowledgeAndConfirm() {
  fireEvent.click(q('[data-action="pause-acknowledge"]')!)
  fireEvent.click(q('[data-action="pause-confirm"]')!)
  await settle()
}

describe("pausing a webhook-only workflow", () => {
  it("reads the pause preview without cache, says the risks before acting, and confirms with the exact body", async () => {
    host({ post: () => json({ revision: "1", paused: true }) })
    await mount()
    expect(calls[0]).toMatchObject({ method: "GET", path: `/api/v1/workflows/${ENC}/pause?action=pause`, cache: "no-store" })
    expect(panel().dataset.pauseState).toBe("active")
    await open("pause")
    expect(dialog()!.open).toBe(true)
    expect(dialog()!.dataset.pauseAction).toBe("pause")
    const risks = q("[data-pause-risks]")!.textContent!
    for (const words of ["n’arrête pas les exécutions déjà démarrées", "au plus 100 exécutions non terminées", "refus temporaire", "ni arrêtée ni supprimée"]) expect(risks).toContain(words)
    expect(q('[data-pause-warning="runtime_checks_apply"]')).toBeTruthy()
    // The confirmation waits for the acknowledgement.
    expect((q('[data-action="pause-confirm"]') as HTMLButtonElement).disabled).toBe(true)
    // The token is never shown.
    expect(document.body.textContent).not.toContain(TOKEN_A)
    host({ pause: preview("pause", { control: { paused: true, revision: "1", watermark: "0" }, blockers: [{ code: "already_paused", runs: null }], preview_token: null }),
      post: () => json({ revision: "1", paused: true }) })
    await acknowledgeAndConfirm()
    expect(posts()).toHaveLength(1)
    const [post] = posts()
    expect(post.path).toBe(`/api/v1/workflows/${ENC}/pause`)
    expect(post.body).toBe(JSON.stringify({ preview_token: TOKEN_A, acknowledge: "pause_does_not_stop_started_runs" }))
    expect(post.headers).toMatchObject({ "content-type": "application/json", "x-assistant-request": "1" })
    expect(dialog()).toBeNull()
    expect(panel().dataset.pauseState).toBe("paused")
    expect(q('[data-pause-notice="done"]')!.textContent).toContain("Pause enregistrée (révision 1)")
    expect(q('[data-action="resume-open"]')).toBeTruthy()
    expect(localStorage.length + sessionStorage.length).toBe(0)
    expect(location.href).not.toContain(TOKEN_A)
  })

  it("keeps a revision above 2^53 exact, as text", async () => {
    const big = "9007199254740993"
    const paused = preview("pause", { control: { paused: true, revision: big, watermark: "0" }, blockers: [{ code: "already_paused", runs: null }], preview_token: null })
    host({ post: () => new Response(`{"revision":"${big}","paused":true}`, { status: 200, headers: { "content-type": "application/json" } }) })
    await mount()
    await open("pause")
    host({ pause: paused, post: () => new Response(`{"revision":"${big}","paused":true}`, { status: 200, headers: { "content-type": "application/json" } }) })
    await acknowledgeAndConfirm()
    expect(q('[data-pause-notice="done"]')!.textContent).toContain(`révision ${big}`)
  })

  it("keeps the dialog dismissable without sending anything", async () => {
    host({ post: () => json({ revision: "1", paused: true }) })
    await mount()
    await open("pause")
    expect(document.activeElement).toBe(q('[data-action="pause-cancel"]'))
    fireEvent.click(q('[data-action="pause-cancel"]')!)
    await settle()
    expect(dialog()).toBeNull()
    expect(posts()).toHaveLength(0)
  })
})

describe("resuming a paused workflow", () => {
  const queued = preview("resume", {
    counts: { total: 3, legacy_held: 1, queued: 1, started: 1, cancel_requested: 1 },
    runs: [run(1, "legacy_held", null), run(2, "queued", "1"), { ...run(3, "started", "2"), cancel_requested: true }],
    warnings: [{ code: "legacy_held_not_delivered", runs: 1 }, { code: "queued_runs", runs: 1 }, { code: "started_may_continue", runs: 1 },
      { code: "cancel_requested", runs: 1 }, { code: "runtime_checks_apply", runs: null }],
  })

  it("persists across reloads: the panel reads the resume preview once paused", async () => {
    host({ pause: preview("pause", { control: { paused: true, revision: "1", watermark: "0" }, blockers: [{ code: "already_paused", runs: null }], preview_token: null }), resume: queued })
    await mount()
    expect(calls.map((c) => c.path)).toEqual([`/api/v1/workflows/${ENC}/pause?action=pause`, `/api/v1/workflows/${ENC}/pause?action=resume`])
    expect(panel().dataset.pauseState).toBe("paused")
    expect(q('[data-pause-count="total"]')!.textContent).toContain("3")
  })

  it("lists every held run with its class and version, warns of costs, and posts the resume acknowledgement", async () => {
    const state = host({ pause: preview("pause", { control: { paused: true, revision: "1", watermark: "0" }, blockers: [{ code: "already_paused", runs: null }], preview_token: null }),
      resume: queued, post: () => json({ revision: "2", paused: false }) })
    await mount()
    await open("resume")
    const risks = q("[data-pause-risks]")!.textContent!
    for (const words of ["appeler des outils ou un modèle, et entraîner des coûts", "peuvent changer", "jamais libérées", "reste arrêtée", "Mode parallèle"]) expect(risks).toContain(words)
    const rows = [...document.querySelectorAll<HTMLElement>("[data-pause-run-id]")]
    expect(rows.map((r) => [r.dataset.pauseRunId, r.dataset.pauseRunClass])).toEqual([[`event:1:${ID}`, "legacy_held"], [`event:2:${ID}`, "queued"], [`event:3:${ID}`, "started"]])
    expect(rows[0].textContent).toContain("sans version")
    expect(rows[2].textContent).toContain("version 2")
    expect(rows[2].textContent).toContain("annulation demandée")
    expect(q('[data-pause-warning="queued_runs"]')!.textContent).toContain("1 exécution en file peut démarrer à la reprise")
    state.pause = preview("pause")
    await acknowledgeAndConfirm()
    expect(posts()[0].path).toBe(`/api/v1/workflows/${ENC}/resume`)
    expect(posts()[0].body).toBe(JSON.stringify({ preview_token: TOKEN_A, acknowledge: "resume_may_start_calls_and_costs" }))
    expect(panel().dataset.pauseState).toBe("active")
  })

  it("on 409 after a new webhook, reads the new preview and asks for a renewed acknowledgement; nothing is resent", async () => {
    const state = host({ pause: preview("pause", { control: { paused: true, revision: "1", watermark: "1" }, blockers: [{ code: "already_paused", runs: null }], preview_token: null }),
      resume: preview("resume", { counts: { total: 1, legacy_held: 0, queued: 1, started: 0, cancel_requested: 0 }, runs: [run(1)], warnings: [{ code: "queued_runs", runs: 1 }] }),
      post: () => problem(409, "preview_changed") })
    await mount()
    await open("resume")
    state.resume = preview("resume", { control: { paused: true, revision: "1", watermark: "2" }, counts: { total: 2, legacy_held: 0, queued: 2, started: 0, cancel_requested: 0 },
      runs: [run(1), run(2)], warnings: [{ code: "queued_runs", runs: 2 }], preview_token: TOKEN_B })
    await acknowledgeAndConfirm()
    expect(posts()).toHaveLength(1)
    expect(q('[data-pause-notice="stale"]')!.textContent).toContain("Rien n’a été modifié")
    expect(document.querySelectorAll("[data-pause-run-id]")).toHaveLength(2)
    const box = q('[data-action="pause-acknowledge"]') as HTMLInputElement
    expect(box.checked).toBe(false)
    expect((q('[data-action="pause-confirm"]') as HTMLButtonElement).disabled).toBe(true)
    state.post = () => json({ revision: "2", paused: false })
    state.pause = preview("pause")
    await acknowledgeAndConfirm()
    expect(posts()).toHaveLength(2)
    expect(JSON.parse(posts()[1].body!).preview_token).toBe(TOKEN_B)
  })

  it("a lost response is read again with GET only, and is not called a success", async () => {
    host({ pause: preview("pause", { control: { paused: true, revision: "1", watermark: "0" }, blockers: [{ code: "already_paused", runs: null }], preview_token: null }),
      post: () => { throw new TypeError("network") } })
    await mount()
    await open("resume")
    const before = calls.length
    await acknowledgeAndConfirm()
    expect(posts()).toHaveLength(1)
    expect(calls.slice(before).filter((c) => c.method === "GET").map((c) => c.path)).toEqual([`/api/v1/workflows/${ENC}/pause?action=resume`])
    const notice = q('[data-pause-notice="unknown"]')!.textContent!
    expect(notice).toContain("on ne sait pas si l’action a été appliquée")
    expect(notice).toContain("Rien n’a été renvoyé")
    expect(document.body.textContent).not.toContain("Reprise enregistrée")
    expect((q('[data-action="pause-acknowledge"]') as HTMLInputElement).checked).toBe(false)
  })

  it("a 5xx answer is unknown and the failed re-read is said, with no confirmation offered", async () => {
    let failGet = false
    host({ pause: preview("pause", { control: { paused: true, revision: "1", watermark: "0" }, blockers: [{ code: "already_paused", runs: null }], preview_token: null }),
      post: () => { failGet = true; return new Response("bad gateway", { status: 502 }) } })
    const inner = route
    route = (c) => failGet && c.method === "GET" ? new Response(null, { status: 503 }) : inner(c)
    await mount()
    await open("resume")
    await acknowledgeAndConfirm()
    expect(posts()).toHaveLength(1)
    expect(q('[data-pause-notice="unknown"]')!.textContent).toContain("on ne sait pas si l’action a été appliquée")
    expect(dialog()!.textContent).toContain("L’état n’a pas pu être relu")
    expect(q('[data-action="pause-confirm"]')).toBeNull()
    expect(document.body.textContent).not.toContain("Reprise enregistrée")
  })

  it("a persona paused blocks the resume: no button, the reason in words", async () => {
    host({ pause: preview("pause", { control: { paused: true, revision: "1", watermark: "0" }, blockers: [{ code: "already_paused", runs: null }], preview_token: null }),
      resume: preview("resume", { persona: { id: "coordinator", exists: true, state: "paused" }, blockers: [{ code: "persona_unavailable", runs: null }],
        warnings: [{ code: "persona_unavailable", runs: null }], preview_token: null }) })
    await mount()
    expect(q('[data-pause-blocker="persona_unavailable"]')!.textContent).toContain("persona")
    expect(q('[data-action="resume-open"]')).toBeNull()
  })

  it("a stopped source stays stopped: the page says so and never offers to reopen it", async () => {
    host({ pause: preview("pause", { control: { paused: true, revision: "1", watermark: "0" }, blockers: [{ code: "already_paused", runs: null }], preview_token: null }),
      resume: preview("resume", { source: { state: "stopped", generation: "1", target_matches: true, approved: true }, warnings: [{ code: "source_stopped", runs: null }, { code: "runtime_checks_apply", runs: null }] }),
      post: () => json({ revision: "2", paused: false }) })
    await mount()
    await open("resume")
    expect(q('[data-pause-warning="source_stopped"]')!.textContent).toContain("arrêtée et le restera")
    expect(dialog()!.textContent).toContain("arrêtée (elle le restera)")
    expect(document.body.textContent).not.toMatch(/rouvrir la source|réactiver|supprimer la source/i)
    expect(calls.some((c) => c.path.includes("/sources/"))).toBe(false)
  })
})

describe("pausing and resuming any workflow", () => {
  const cronOnly: WorkflowItem = { ...webhookOnly, subscriptions: [{ kind: "clock.cron", version: 1 }] }
  const noteOnly: WorkflowItem = { ...webhookOnly, subscriptions: [{ kind: "owner.note", version: 1 }] }
  const paused = preview("pause", {
    control: { paused: true, revision: "1", watermark: "0" },
    blockers: [{ code: "already_paused", runs: null }],
    sentences: [],
    preview_token: null,
  })

  it("lists the cron pause sentence before confirming a pause", async () => {
    const sentence = "Les échéances du cron manquées seront rattrapées à la reprise selon catch_up (once : une seule exécution)."
    host({ pause: preview("pause", { source: null, sentences: [sentence] }) })
    render(<WorkflowPause workflow={cronOnly} onSignedOut={() => {}} />)
    await settle()
    await open("pause")
    expect(q("[data-pause-sentence]")!.textContent).toBe(sentence)
    expect(q("[data-pause-risks]")!.textContent).toContain(sentence)
    expect(dialog()!.textContent).not.toMatch(/indisponible/i)
    expect(dialog()!.textContent).not.toMatch(/webhook/i)
  })

  it("shows a note workflow's panel and its pause sentence", async () => {
    const sentence = "Une note envoyée pendant la pause sera refusée."
    host({ pause: preview("pause", { source: null, sentences: [sentence] }) })
    render(<WorkflowPause workflow={noteOnly} onSignedOut={() => {}} />)
    await settle()
    expect(panel().dataset.pauseState).toBe("active")
    await open("pause")
    expect(q("[data-pause-sentence]")!.textContent).toBe(sentence)
    expect(dialog()!.textContent).not.toMatch(/indisponible/i)
    expect(dialog()!.textContent).not.toMatch(/webhook/i)
  })

  it("lists the cron occurrences a resume will start", async () => {
    host({
      pause: paused,
      resume: preview("resume", {
        source: null,
        counts: { total: 0, legacy_held: 0, queued: 0, started: 0, cancel_requested: 0 },
        warnings: [{ code: "runtime_checks_apply", runs: null }],
        cron_occurrences: ["2026-12-09T09:05:00Z", "2026-12-09T09:10:00Z"],
      }),
    })
    render(<WorkflowPause workflow={cronOnly} onSignedOut={() => {}} />)
    await settle()
    await open("resume")
    const line = q("[data-pause-cron-occurrences]")!.textContent!
    expect(line).toContain("2 échéances du cron :")
    expect(line).toContain("09:05")
    expect(line).toContain("09:10")
    expect(dialog()!.textContent).toContain("2 échéances du cron :")
  })

  it("lists the overdue clock-once instant and queued runs a resume will start", async () => {
    host({
      pause: paused,
      resume: preview("resume", {
        source: null,
        counts: { total: 1, legacy_held: 0, queued: 1, started: 0, cancel_requested: 0 },
        runs: [run(1)],
        warnings: [{ code: "queued_runs", runs: 1 }, { code: "runtime_checks_apply", runs: null }],
        clock_once: "2026-12-09T11:00:00+01:00",
      }),
    })
    render(<WorkflowPause workflow={{ ...webhookOnly, subscriptions: [{ kind: "clock.once", version: 1 }] }} onSignedOut={() => {}} />)
    await settle()
    await open("resume")
    expect(q("[data-pause-clock-once]")!.textContent).toContain("échéance ponctuelle de 11:00")
    expect(q("[data-pause-starting]")!.textContent).toContain(`event:1:${ID}`)
  })
})

describe("over the limit and unreadable previews", () => {
  it("101 unfinished runs: exact count, no list presented as complete, no confirmation", async () => {
    host({ pause: preview("pause", { control: { paused: true, revision: "1", watermark: "101" }, blockers: [{ code: "already_paused", runs: null }], preview_token: null }),
      resume: preview("resume", { counts: { total: 101, legacy_held: 0, queued: 101, started: 0, cancel_requested: 0 }, complete: false, runs: [],
        blockers: [{ code: "backlog_over_limit", runs: 101 }], warnings: [{ code: "queued_runs", runs: 101 }], preview_token: null }) })
    await mount()
    expect(q('[data-pause-count="total"]')!.textContent).toContain("101")
    expect(q('[data-pause-blocker="backlog_over_limit"]')!.textContent).toContain("101 exécutions non terminées, plus que la limite de 100")
    expect(q('[data-action="resume-open"]')).toBeNull()
  })

  it("rejects shapes it cannot trust", () => {
    const ok = preview("resume", { counts: { total: 1, legacy_held: 0, queued: 1, started: 0, cancel_requested: 0 }, runs: [run(1)] })
    expect(parsePausePreview(ok, "resume", ID)).not.toBeNull()
    for (const bad of [
      { ...ok, action: "pause" },
      { ...ok, workflow: { id: "other", state: "enabled", mode: "parallel", active_version: "1" } },
      { ...ok, control: { paused: true, revision: 1, watermark: "0" } },
      { ...ok, runs: [{ ...run(1), sequence: 1 }] },
      { ...ok, runs: [{ ...run(1), version: 1 }] },
      { ...ok, runs: [] },
      { ...ok, counts: { total: 2, legacy_held: 0, queued: 1, started: 0, cancel_requested: 0 } },
      { ...ok, complete: false },
      { ...ok, preview_token: "A".repeat(64) },
      { ...ok, preview_token: null },
      { ...ok, blockers: [{ code: "version_drift", runs: null }] },
      { ...ok, acknowledge: "pause_does_not_stop_started_runs" },
      { ...ok, source: { state: "deleted", generation: "1", target_matches: true, approved: true } },
      { ...ok, warnings: [{ code: "queued_runs", runs: -1 }] },
    ]) expect(parsePausePreview(bad, "resume", ID)).toBeNull()
  })

  it("an unknown warning or blocker hides nothing and enables nothing", async () => {
    host({ pause: preview("pause", { warnings: [{ code: "runtime_checks_apply", runs: null }, { code: "brand_new_risk", runs: 3 }] }) })
    await mount()
    expect(panel().dataset.pauseState).toBe("unreadable")
    expect(q("[data-pause-unreadable]")!.textContent).toContain("brand_new_risk")
    expect(q('[data-action="pause-open"]')).toBeNull()
    cleanup()
    host({ pause: preview("pause", { blockers: [{ code: "mystery", runs: null }], preview_token: null }) })
    await mount()
    expect(panel().dataset.pauseState).toBe("unreadable")
    expect(q('[data-action="pause-open"]')).toBeNull()
  })

  it("a code is known only by its own sentence, never by a name every object has", () => {
    for (const code of ["toString", "constructor"]) {
      expect(parsePausePreview(preview("pause", { warnings: [{ code, runs: null }] }), "pause", ID)!.unknown).toEqual([code])
    }
  })

  it("an unreadable answer shows no action", async () => {
    route = () => json({ action: "pause", nope: true })
    await mount()
    expect(panel().dataset.pauseState).toBe("error")
    expect(q('[data-action="pause-open"]')).toBeNull()
  })

  it("a 401 signs out", async () => {
    route = () => problem(401, "unauthorized")
    const out = vi.fn()
    await mount(out)
    expect(out).toHaveBeenCalled()
  })

  it("a 403 on confirmation says it was refused and changed nothing", async () => {
    host({ post: () => problem(403, "forbidden") })
    await mount()
    await open("pause")
    await acknowledgeAndConfirm()
    expect(q('[data-pause-notice="refused"]')!.textContent).toContain("Rien n’a été modifié")
  })
})

describe("which workflows show the control", () => {
  it("shows the control for a clock workflow and reads its preview", async () => {
    host({ pause: preview("pause", { source: null, sentences: ["L'échéance ponctuelle passée pendant la pause s'exécutera une fois à la reprise."] }) })
    render(<WorkflowPause workflow={{ ...webhookOnly, subscriptions: [{ kind: "clock.once", version: 1 }] }} onSignedOut={() => {}} />)
    await settle()
    expect(panel()).toBeTruthy()
    expect(panel().dataset.pauseState).toBe("active")
    expect(calls[0].path).toContain("/pause?action=pause")
  })

  it("shows the control when webhook is one trigger among others", async () => {
    host({ pause: preview("pause", { source: null, sentences: ["Les nouveaux webhooks sont gardés en file, au plus 100 exécutions non terminées (en file, retenues, en cours et en attente). Au-delà, l’expéditeur reçoit un refus temporaire."] }) })
    render(<WorkflowPause workflow={{ ...webhookOnly, subscriptions: [{ kind: "webhook.wake", version: 1 }, { kind: "demo.invoice", version: 1 }] }} onSignedOut={() => {}} />)
    await settle()
    expect(panel().dataset.pauseState).toBe("active")
    expect(q('[data-action="pause-open"]')).toBeTruthy()
  })

  it("sits in the workflow inspector beside the existing source stop, without any mail wording", async () => {
    window.location.hash = `#workflows/${ENC}`
    const detail = { ...webhookOnly, active_version: 1, outputs: [], graph: { nodes: [{ id: "event", kind: "trigger", label: "webhook.wake@1" }], edges: [] } }
    route = (c) => {
      if (c.path.startsWith("/api/v1/workflows?")) return json({ items: [webhookOnly], watermark: 0 })
      if (c.path === `/api/v1/workflows/${ENC}`) return json(detail)
      if (c.path === "/api/v1/sources/webhook") return json({ status: "accepting", configured: true, listener_eligible: true, accepting: true,
        webhook: { source: "webhook", kind: "webhook.wake@1", generation: 1, workflow: ID, state: "active", approved: true } })
      if (c.path.startsWith(`/api/v1/workflows/${ENC}/pause?action=pause`)) return json(preview("pause"))
      if (c.path.startsWith("/api/v1/runs?")) return json({ items: [], watermark: 0 })
      return new Response(null, { status: 404 })
    }
    render(<EngineWorkflows onSignedOut={() => {}} cards={[]} />)
    await settle(); await settle()
    const inspector = q('[data-section="workflow-inspector"]')!
    expect(inspector.querySelector('[data-section="workflow-pause"]')).toBeTruthy()
    expect(q('[data-action="webhook-stop"]')).toBeTruthy()
    expect(q('[data-section="workflow-pause"]')!.textContent).not.toMatch(/mail|courriel/i)
    window.location.hash = ""
  })
})

/** A response the test releases by hand, to hold a confirmation in flight. */
function deferred() {
  let resolve!: (r: Response) => void
  let reject!: (e: unknown) => void
  const promise = new Promise<Response>((ok, ko) => { resolve = ok; reject = ko })
  return { promise, resolve, reject }
}

describe("one confirmation in flight at a time", () => {
  it("a delayed POST survives clicks, Escape, a forced close and a reopen attempt, and is sent once", async () => {
    const pending = deferred()
    host({ post: () => pending.promise })
    await mount()
    await open("pause")
    fireEvent.click(q('[data-action="pause-acknowledge"]')!)
    const confirm = q('[data-action="pause-confirm"]')!
    fireEvent.click(confirm)
    await settle()
    fireEvent.click(confirm)
    fireEvent.click(q('[data-action="pause-cancel"]')!)
    expect((q('[data-action="pause-cancel"]') as HTMLButtonElement).disabled).toBe(true)
    const escape = new Event("cancel", { cancelable: true })
    dialog()!.dispatchEvent(escape)
    expect(escape.defaultPrevented).toBe(true)
    expect(dialog()).toBeTruthy()
    expect(q("[data-pause-sending]")).toBeTruthy()
    // A browser may still close it (a repeated Escape): the panel keeps the lock and the answer.
    act(() => dialog()!.close())
    await settle()
    expect(dialog()).toBeNull()
    expect(q("[data-pause-sending]")!.textContent).toContain("réponse attendue")
    const reopen = q('[data-action="pause-open"]') as HTMLButtonElement
    expect(reopen.disabled).toBe(true)
    fireEvent.click(reopen)
    await settle()
    expect(dialog()).toBeNull()
    expect(posts()).toHaveLength(1)
    const before = calls.length
    await act(async () => { pending.reject(new TypeError("network")) })
    await settle()
    expect(posts()).toHaveLength(1)
    expect(calls.slice(before).every((c) => c.method === "GET")).toBe(true)
    expect(q('[data-pause-notice="unknown"]')!.textContent).toContain("on ne sait pas si l’action a été appliquée")
    expect(document.body.textContent).not.toContain("Pause enregistrée")
    expect((q('[data-action="pause-open"]') as HTMLButtonElement).disabled).toBe(false)
  })

  it("a delayed success after a forced close is reported by the panel, still with one POST", async () => {
    const pending = deferred()
    const state = host({ post: () => pending.promise })
    await mount()
    await open("pause")
    await acknowledgeAndConfirm()
    act(() => dialog()!.close())
    await settle()
    state.pause = preview("pause", { control: { paused: true, revision: "1", watermark: "0" }, blockers: [{ code: "already_paused", runs: null }], preview_token: null })
    await act(async () => { pending.resolve(json({ revision: "1", paused: true })) })
    await settle()
    expect(posts()).toHaveLength(1)
    expect(q('[data-pause-notice="done"]')!.textContent).toContain("Pause enregistrée (révision 1)")
    expect(panel().dataset.pauseState).toBe("paused")
  })

  it("leaving the page while a POST is in flight sends nothing more and keeps no state", async () => {
    const pending = deferred()
    host({ post: () => pending.promise })
    await mount()
    await open("pause")
    await acknowledgeAndConfirm()
    cleanup()
    const before = calls.length
    await act(async () => { pending.resolve(json({ revision: "1", paused: true })) })
    await settle()
    expect(posts()).toHaveLength(1)
    expect(calls.length).toBe(before)
    expect(panel()).toBeNull()
  })
})

describe("the source is told apart from the workflow's pause", () => {
  it("a stopped source is said stopped, never active, and never offered to reopen", async () => {
    host({ pause: preview("pause", { source: { state: "stopped", generation: "2", target_matches: true, approved: true }, warnings: [{ code: "source_stopped", runs: null }] }) })
    await mount()
    expect(panel().textContent).not.toContain("Réception active")
    expect(panel().textContent).toContain("Workflow pas en pause")
    expect(q("[data-pause-source]")!.dataset.pauseSource).toBe("stopped")
    expect(q("[data-pause-source]")!.textContent).toContain("ne la rouvre pas")
    expect(panel().textContent).not.toMatch(/source webhook active/i)
  })

  it("a source bound to another version or workflow is said not bound", async () => {
    host({ pause: preview("pause", { source: { state: "active", generation: "2", target_matches: true, approved: false }, warnings: [{ code: "source_not_bound", runs: null }] }) })
    await mount()
    expect(q("[data-pause-source]")!.dataset.pauseSource).toBe("not_bound")
    expect(q("[data-pause-source]")!.textContent).toContain("non liée")
  })

  it("no source at all, and an active bound one", async () => {
    host({ pause: preview("pause", { source: null }) })
    await mount()
    expect(q("[data-pause-source]")!.dataset.pauseSource).toBe("none")
    cleanup()
    host({})
    await mount()
    expect(q("[data-pause-source]")!.dataset.pauseSource).toBe("active")
  })
})

describe("the words before resuming", () => {
  it("warn that old events may act out of place, with no promise on cost or availability, in plain French", async () => {
    host({ pause: preview("pause", { control: { paused: true, revision: "1", watermark: "0" }, blockers: [{ code: "already_paused", runs: null }], preview_token: null }),
      resume: preview("resume", { counts: { total: 2, legacy_held: 1, queued: 1, started: 0, cancel_requested: 0 }, runs: [run(1, "legacy_held", null), run(2)],
        warnings: [{ code: "legacy_held_not_delivered", runs: 1 }, { code: "queued_runs", runs: 1 }, { code: "runtime_checks_apply", runs: null }] }) })
    await mount()
    await open("resume")
    const risks = q("[data-pause-risks]")!.textContent!
    expect(risks).toContain("ne sont plus appropriées aujourd’hui")
    expect(risks).toContain("leur disponibilité et le coût ne sont pas garantis")
    expect(risks).not.toMatch(/\b(démarreront|garanti que|sera vérifié)\b/)
    const texts = [...document.querySelectorAll("[data-pause-risks] li, [data-pause-warning], [data-pause-blocker]")].map((n) => n.textContent!)
    expect(texts.length).toBeGreaterThan(5)
    for (const text of texts) {
      expect(text).not.toContain("'")
      expect(text).not.toMatch(/ {2}|\s[,.]/)
      expect(text).toMatch(/[.]$/)
    }
  })
})

describe("a complete list must agree with its counts", () => {
  const paused = preview("pause", { control: { paused: true, revision: "1", watermark: "0" }, blockers: [{ code: "already_paused", runs: null }], preview_token: null })
  const counts = { total: 2, legacy_held: 0, queued: 2, started: 0, cancel_requested: 0 }

  it("accepts what the engine emits: held without version, queued and started on one, 64-bit sequences kept as text", () => {
    const body = preview("resume", { counts: { total: 3, legacy_held: 1, queued: 1, started: 1, cancel_requested: 1 },
      runs: [run(1, "legacy_held", null), { ...run(2, "queued", "1"), sequence: "9223372036854775807" }, { ...run(3, "started", "1"), cancel_requested: true, claim_generation: "4" }] })
    const parsed = parsePausePreview(body, "resume", ID)!
    expect(parsed).not.toBeNull()
    expect(parsed.runs[1].sequence).toBe("9223372036854775807")
  })

  for (const [name, over] of [
    ["the same run twice", { counts, runs: [run(1), run(1)] }],
    ["classes that do not add up", { counts, runs: [run(1), run(2, "started")] }],
    ["cancellations that do not add up", { counts, runs: [run(1), { ...run(2), cancel_requested: true }] }],
    ["a sequence that is not an integer", { counts, runs: [run(1), { ...run(2), sequence: "2.5" }] }],
    ["a queued run without a version", { counts, runs: [run(1), run(2, "queued", null)] }],
    ["a started run without a version", { counts: { total: 2, legacy_held: 0, queued: 1, started: 1, cancel_requested: 0 }, runs: [run(1), run(2, "started", null)] }],
    ["a legacy held run with a version", { counts: { total: 2, legacy_held: 1, queued: 1, started: 0, cancel_requested: 0 }, runs: [run(1, "legacy_held", "1"), run(2)] }],
  ] as const) {
    it(`refuses ${name}, even with a well-formed token, and offers only a re-read`, async () => {
      expect(parsePausePreview(preview("resume", over), "resume", ID)).toBeNull()
      host({ pause: paused, resume: preview("resume", over), post: () => json({ revision: "2", paused: false }) })
      await mount()
      expect(panel().dataset.pauseState).toBe("error")
      expect(q('[data-action="resume-open"]')).toBeNull()
      expect(q('[data-action="pause-reread"]')).toBeTruthy()
      expect(posts()).toHaveLength(0)
    })
  }
})

describe("review follow-ups", () => {
  it("keeps the unknown outcome on the panel when the POST fails before the native close event", async () => {
    const pending = deferred()
    host({ pause: preview("pause", { control: { paused: true, revision: "1", watermark: "0" }, blockers: [{ code: "already_paused", runs: null }], preview_token: null }),
      post: () => pending.promise })
    await mount()
    await open("resume")
    await acknowledgeAndConfirm()
    // The browser is closing the dialog, but its close event has not fired yet when the answer is lost.
    await act(async () => { pending.reject(new TypeError("network")) })
    await settle()
    expect(dialog()).toBeTruthy()
    expect(dialog()!.querySelector('[data-pause-notice="unknown"]')).toBeTruthy()
    act(() => { dialog()!.dispatchEvent(new Event("close")) })
    await settle()
    expect(dialog()).toBeNull()
    expect(panel().querySelector('[data-pause-notice="unknown"]')!.textContent).toContain("on ne sait pas si l’action a été appliquée")
    expect(document.body.textContent).not.toContain("Reprise enregistrée")
    expect(posts()).toHaveLength(1)
  })

  it("never claims that an active, bound source receives events", async () => {
    host({})
    await mount()
    const line = q('[data-pause-source="active"]')!.textContent!
    expect(line).toContain("configurée active")
    expect(line).toContain("dépend du service et de son état courant")
    expect(line).not.toMatch(/admet|accepte|reçoit/)
  })

  it("reads the preview again once the owner stops the source from the same page, without polling", async () => {
    vi.spyOn(window, "confirm").mockReturnValue(true)
    window.location.hash = `#workflows/${ENC}`
    let stopped = false
    const detail = { ...webhookOnly, outputs: [], graph: { nodes: [{ id: "event", kind: "trigger", label: "webhook.wake@1" }], edges: [] } }
    const source = () => ({ status: stopped ? "stopped" : "accepting", configured: true, listener_eligible: true, accepting: !stopped,
      webhook: { source: "webhook", kind: "webhook.wake@1", generation: 1, workflow: ID, state: stopped ? "stopped" : "active", approved: true } })
    route = (c) => {
      if (c.path.startsWith("/api/v1/workflows?")) return json({ items: [webhookOnly], watermark: 0 })
      if (c.path === `/api/v1/workflows/${ENC}`) return json(detail)
      if (c.path === "/api/v1/sources/webhook/stop") { stopped = true; return new Response(null, { status: 204 }) }
      if (c.path === "/api/v1/sources/webhook") return json(source())
      if (c.path === `/api/v1/workflows/${ENC}/pause?action=pause`) return json(preview("pause", stopped
        ? { source: { state: "stopped", generation: "1", target_matches: true, approved: true }, warnings: [{ code: "source_stopped", runs: null }] } : {}))
      if (c.path.startsWith("/api/v1/runs?")) return json({ items: [], watermark: 0 })
      return new Response(null, { status: 404 })
    }
    render(<EngineWorkflows onSignedOut={() => {}} cards={[]} />)
    await settle(); await settle()
    expect(q("[data-pause-source]")!.dataset.pauseSource).toBe("active")
    const reads = () => calls.filter((c) => c.path.includes("/pause?")).length
    const before = reads()
    fireEvent.click(q('[data-action="webhook-stop"]')!)
    await settle(); await settle(); await settle()
    expect(q("[data-pause-source]")!.dataset.pauseSource).toBe("stopped")
    expect(reads()).toBe(before + 1)
    await settle(); await settle()
    expect(reads()).toBe(before + 1)
    window.location.hash = ""
    vi.restoreAllMocks()
  })
})

describe("late answers and source stops", () => {
  const pausedPreview = preview("pause", { control: { paused: true, revision: "1", watermark: "0" }, blockers: [{ code: "already_paused", runs: null }], preview_token: null })

  it("an older success whose re-read returns late never replaces a newer unknown outcome", async () => {
    const lateRead = deferred()
    let holdNext = false
    let paused = false
    route = (c) => {
      if (c.method === "POST" && c.path.endsWith("/pause")) { paused = true; holdNext = true; return json({ revision: "1", paused: true }) }
      if (c.method === "POST" && c.path.endsWith("/resume")) throw new TypeError("network")
      if (c.path === `/api/v1/workflows/${ENC}/pause?action=pause`) {
        if (holdNext) { holdNext = false; return lateRead.promise }
        return json(paused ? pausedPreview : preview("pause"))
      }
      if (c.path === `/api/v1/workflows/${ENC}/pause?action=resume`) return json(preview("resume"))
      return new Response(null, { status: 404 })
    }
    await mount()
    // 1. The pause succeeds; its re-read is held.
    await open("pause")
    await acknowledgeAndConfirm()
    expect(dialog()).toBeNull()
    expect(q('[data-pause-notice="done"]')).toBeNull()
    // 2. A newer manual re-read shows the paused workflow.
    fireEvent.click(q('[data-action="pause-reread"]')!)
    await settle()
    expect(panel().dataset.pauseState).toBe("paused")
    // 3. The resume's answer is lost.
    await open("resume")
    await acknowledgeAndConfirm()
    expect(q('[data-pause-notice="unknown"]')).toBeTruthy()
    fireEvent.click(q('[data-action="pause-cancel"]')!)
    await settle()
    // 4. The first re-read finally answers.
    const before = calls.length
    await act(async () => { lateRead.resolve(json(pausedPreview)) })
    await settle()
    expect(panel().querySelector('[data-pause-notice="unknown"]')!.textContent).toContain("on ne sait pas si l’action a été appliquée")
    expect(document.body.textContent).not.toContain("Pause enregistrée")
    expect(posts()).toHaveLength(2)
    expect(calls.slice(before).every((c) => c.method === "GET")).toBe(true)
  })

  function page(stopped: () => boolean, sourceRead: () => Response, previewRead: () => Response) {
    vi.spyOn(window, "confirm").mockReturnValue(true)
    window.location.hash = `#workflows/${ENC}`
    const detail = { ...webhookOnly, outputs: [], graph: { nodes: [{ id: "event", kind: "trigger", label: "webhook.wake@1" }], edges: [] } }
    let first = true
    route = (c) => {
      if (c.path.startsWith("/api/v1/workflows?")) return json({ items: [webhookOnly], watermark: 0 })
      if (c.path === `/api/v1/workflows/${ENC}`) return json(detail)
      if (c.path === "/api/v1/sources/webhook/stop") { sourceStop(); return new Response(null, { status: 204 }) }
      if (c.path === "/api/v1/sources/webhook") {
        if (first) { first = false; return json({ status: "accepting", configured: true, listener_eligible: true, accepting: true,
          webhook: { source: "webhook", kind: "webhook.wake@1", generation: 1, workflow: ID, state: "active", approved: true } }) }
        return sourceRead()
      }
      if (c.path === `/api/v1/workflows/${ENC}/pause?action=pause`) return stopped() ? previewRead() : json(preview("pause"))
      if (c.path.startsWith("/api/v1/runs?")) return json({ items: [], watermark: 0 })
      return new Response(null, { status: 404 })
    }
    let sourceStop = () => {}
    return { onStop: (f: () => void) => { sourceStop = f } }
  }

  it("after a stop whose status re-read fails, the panel reads its preview again and shows the source stopped", async () => {
    let stopped = false
    const p = page(() => stopped, () => new Response(null, { status: 503 }),
      () => json(preview("pause", { source: { state: "stopped", generation: "1", target_matches: true, approved: true }, warnings: [{ code: "source_stopped", runs: null }] })))
    p.onStop(() => { stopped = true })
    render(<EngineWorkflows onSignedOut={() => {}} cards={[]} />)
    await settle(); await settle()
    expect(q("[data-pause-source]")!.dataset.pauseSource).toBe("active")
    fireEvent.click(q('[data-action="webhook-stop"]')!)
    await settle(); await settle(); await settle()
    expect(q('[data-section="webhook-source"]')!.textContent).toContain("Statut indisponible")
    expect(q("[data-pause-source]")!.dataset.pauseSource).toBe("stopped")
    window.location.hash = ""
    vi.restoreAllMocks()
  })

  it("after a stop, a failed preview re-read says the source is unknown, never active", async () => {
    let stopped = false
    const p = page(() => stopped, () => new Response(null, { status: 503 }), () => new Response(null, { status: 503 }))
    p.onStop(() => { stopped = true })
    render(<EngineWorkflows onSignedOut={() => {}} cards={[]} />)
    await settle(); await settle()
    fireEvent.click(q('[data-action="webhook-stop"]')!)
    await settle(); await settle(); await settle()
    expect(panel().dataset.pauseState).toBe("error")
    expect(q("[data-pause-source]")!.dataset.pauseSource).toBe("unknown")
    expect(panel().textContent).not.toContain("configurée active")
    expect(q('[data-action="pause-open"]')).toBeNull()
    const reads = calls.filter((c) => c.path.includes("/pause?")).length
    await settle(); await settle()
    expect(calls.filter((c) => c.path.includes("/pause?")).length).toBe(reads)
    window.location.hash = ""
    vi.restoreAllMocks()
  })
})

describe("the source status right after a stop", () => {
  it("shows no accepting status and no stop button while the fresh status read is pending, then the stopped one", async () => {
    vi.spyOn(window, "confirm").mockReturnValue(true)
    window.location.hash = `#workflows/${ENC}`
    const detail = { ...webhookOnly, outputs: [], graph: { nodes: [{ id: "event", kind: "trigger", label: "webhook.wake@1" }], edges: [] } }
    const status = (stopped: boolean) => ({ status: stopped ? "stopped" : "accepting", configured: true, listener_eligible: true, accepting: !stopped,
      webhook: { source: "webhook", kind: "webhook.wake@1", generation: 1, workflow: ID, state: stopped ? "stopped" : "active", approved: true } })
    const fresh = deferred()
    let stopped = false
    route = (c) => {
      if (c.path.startsWith("/api/v1/workflows?")) return json({ items: [webhookOnly], watermark: 0 })
      if (c.path === `/api/v1/workflows/${ENC}`) return json(detail)
      if (c.path === "/api/v1/sources/webhook/stop") { stopped = true; return new Response(null, { status: 204 }) }
      if (c.path === "/api/v1/sources/webhook") return stopped ? fresh.promise : json(status(false))
      if (c.path === `/api/v1/workflows/${ENC}/pause?action=pause`) return json(preview("pause", stopped
        ? { source: { state: "stopped", generation: "1", target_matches: true, approved: true }, warnings: [{ code: "source_stopped", runs: null }] } : {}))
      if (c.path.startsWith("/api/v1/runs?")) return json({ items: [], watermark: 0 })
      return new Response(null, { status: 404 })
    }
    render(<EngineWorkflows onSignedOut={() => {}} cards={[]} />)
    await settle(); await settle()
    const box = () => q('[data-section="webhook-source"]')!
    expect(box().querySelector('[data-webhook-status="accepting"]')).toBeTruthy()
    fireEvent.click(q('[data-action="webhook-stop"]')!)
    await settle(); await settle()
    // The fresh read is pending: nothing says the source accepts events, and no stop can be sent.
    expect(box().textContent).not.toContain("La source accepte les événements")
    expect(box().querySelector("[data-webhook-status]")).toBeNull()
    const stop = q('[data-action="webhook-stop"]') as HTMLButtonElement | null
    expect(stop === null || stop.disabled).toBe(true)
    expect(box().textContent).toContain("Lecture du statut")
    await act(async () => { fresh.resolve(json(status(true))) })
    await settle()
    expect(box().querySelector('[data-webhook-status="stopped"]')).toBeTruthy()
    expect((q('[data-action="webhook-stop"]') as HTMLButtonElement).disabled).toBe(true)
    expect(calls.filter((c) => c.path === "/api/v1/sources/webhook/stop")).toHaveLength(1)
    window.location.hash = ""
    vi.restoreAllMocks()
  })
})
