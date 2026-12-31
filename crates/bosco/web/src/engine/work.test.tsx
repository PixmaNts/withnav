// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"

/**
 * Travail and Aujourd'hui on the engine host. A fake host keeps the board and answers as Bosco does:
 * POST /api/v1/tasks 201, GET /api/v1/tasks/{id} with its revision, PATCH with If-Match
 * (412 task_changed, 409 transition_refused, 422 invalid), POST .../done. Every request is recorded.
 */
type Call = { method: string; path: string; headers: Record<string, string>; body: string | null }
type Reply = { status: number; body?: unknown; etag?: string }
let calls: Call[] = []

type Task = Record<string, unknown> & { id: string; title: string; state: string; kind: string; revision: number; assignee: { kind: string; id?: string } }
const t = (id: string, over: Partial<Task>): Task => ({
  id, title: id, description: "", kind: "task", category: "maison", state: "todo", assignee: { kind: "owner" }, creator: { kind: "owner" },
  provenance: "owner", revision: 0, ...over,
})
function board(): Task[] {
  return [
    t("t-team", { title: "Comparer les assurances", assignee: { kind: "persona", id: "budget" }, creator: { kind: "persona", id: "bosco" }, provenance: "persona" }),
    t("t-mine", { title: "Payer la cantine", category: "factures", due_at: "2099-12-18T22:59:00Z", revision: 3, description: "Avant vendredi." }),
    t("t-blocked", { title: "Renouveler le passeport", state: "blocked", assignee: { kind: "persona", id: "ops" }, revision: 1 }),
    t("t-failed", { title: "Synchroniser les photos", state: "failure", assignee: { kind: "persona", id: "ops" } }),
    t("t-waiting", { title: "Reçu de la crèche", state: "waiting", assignee: { kind: "persona", id: "budget" }, creator: { kind: "workflow", id: "creche" }, provenance: "workflow" }),
    t("t-running", { title: "Chercher une lampe", state: "running", assignee: { kind: "persona", id: "shopper" } }),
    t("t-done", { title: "Classer les relevés", state: "done", revision: 2 }),
    t("t-cancelled", { title: "Ancienne idée", state: "cancelled" }),
    t("t-ext", { title: "Facture EDF", provenance: "external", source_label: "boîte familiale", state: "todo", assignee: { kind: "persona", id: "budget" } }),
  ]
}
const detailOf = (x: Task) => ({ evidence: x.id === "t-blocked" ? ["mail:abc"] : [], ...x,
  ...(x.id === "t-blocked" ? { block_reason: "Il faut une photo d’identité récente." } : {}),
  ...(x.wait_reason ? { waiting_for: { kind: "owner", reason: x.wait_reason } }
    : x.waiting_pairs ? { waiting_for: x.waiting_pairs }
    : x.waiting_for !== undefined ? {}
    : x.state === "waiting" ? { waiting_for: { kind: "receipt" } } : {}),
})

/** The host, with the board it serves and an override per request. */
function host(override?: (c: Call, tasks: Task[]) => Reply | undefined | Promise<Reply | undefined>) {
  const tasks = board()
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    const headers: Record<string, string> = {}
    new Headers(init?.headers).forEach((v, k) => { headers[k] = v })
    const c: Call = { method: init?.method ?? "GET", path: url.pathname + url.search, headers, body: typeof init?.body === "string" ? init.body : null }
    calls.push(c)
    const json = (r: Reply) => new Response(r.body === undefined ? null : JSON.stringify(r.body), {
      status: r.status, headers: { "content-type": r.status >= 400 ? "application/problem+json" : "application/json", ...(r.etag ? { etag: r.etag } : {}) },
    })
    const o = await override?.(c, tasks)
    if (o) return json(o)
    if (c.path === "/api/v1/session") return json({ status: 200, body: { via: "cookie", expires_at: "2027-01-08T09:00:00Z" } })
    if (c.path.startsWith("/api/v1/tasks?")) return json({ status: 200, body: { items: tasks.map(({ evidence, result, block_reason, stoppable, auto_hold, interruption, ...item }) => item), watermark: 0 } })
    if (c.path === "/api/v1/proposals") return json({ status: 200, body: { proposals: [] } })
    if (c.path === "/api/v1/questions") return json({ status: 200, body: { items: [] } })
    if (c.path === "/api/v1/personas") return json({ status: 200, body: { personas: ["bosco", "budget", "ops", "shopper"].map((id) => ({ id })) } })
    const withAfter = (b: Record<string, unknown>) => {
      if (!Array.isArray(b.after)) return b
      const { after, ...rest } = b
      return { ...rest, after: (after as string[]).map((id) => {
        const dep = tasks.find((x) => x.id === id)
        return { id, title: dep?.title ?? id, state: dep?.state ?? "todo" }
      }) }
    }
    if (c.path === "/api/v1/tasks" && c.method === "POST") {
      const b = withAfter(JSON.parse(c.body!))
      const created = t("t-new", { ...b, assignee: b.assignee === "owner" ? { kind: "owner" } : { kind: "persona", id: (b.assignee as string).slice(8) } })
      tasks.unshift(created)
      return json({ status: 201, body: detailOf(created) })
    }
    const one = c.path.match(/^\/api\/v1\/tasks\/([^/]+)(\/(?:done|start|relaunch))?$/)
    const found = one && tasks.find((x) => x.id === decodeURIComponent(one[1]))
    if (one && !found) return json({ status: 404, body: { code: "not_found" } })
    if (found && c.method === "GET") return json({ status: 200, body: detailOf(found) })
    if (found && (c.method === "PATCH" || c.method === "POST")) {
      if (c.headers["if-match"] !== `"${found.revision}"`) return json({ status: 412, body: { code: "task_changed", errors: [] } })
      if (one[2] === "/start" || one[2] === "/relaunch") {
        if (c.body !== null) return json({ status: 400, body: { code: "malformed" } })
        if (one[2] === "/relaunch" && found.state !== "failure" && !found.may_have_sent) return json({ status: 409, body: { code: "transition_refused", errors: [] } })
        if (one[2] === "/start" && found.state !== "todo") return json({ status: 409, body: { code: "transition_refused", errors: [] } })
        Object.assign(found, { state: "running", revision: found.revision + 1 })
        return json({ status: 202, body: detailOf(found), etag: `"${found.revision}"` })
      }
      const b = c.method === "POST" ? { state: "done" } : withAfter(JSON.parse(c.body!))
      if (b.state === "waiting") {
        found.wait_reason = b.waiting_for
        delete b.waiting_for
      } else if (b.state) delete found.wait_reason
      if (b.assignee) b.assignee = b.assignee === "owner" ? { kind: "owner" } : { kind: "persona", id: String(b.assignee).slice(8) }
      if (b.due_at === null) { delete b.due_at; delete found.due_at }
      Object.assign(found, b, { revision: found.revision + 1 })
      return json({ status: 200, body: detailOf(found) })
    }
    return json({ status: 404, body: { code: "not_found" } })
  }))
  return tasks
}

const settle = () => act(async () => { for (let i = 0; i < 8; i++) await new Promise((r) => setTimeout(r, 0)) })
async function open(hash: string) {
  location.hash = hash
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
}
const go = async (hash: string) => { await act(async () => { location.hash = hash; window.dispatchEvent(new HashChangeEvent("hashchange")) }); await settle() }
// The dialog is a top-layer popover jsdom does not show: found by its role attribute, its controls with hidden ones.
async function dialog() {
  await waitFor(() => expect(document.querySelector('[role="dialog"]')).toBeTruthy())
  return document.querySelector<HTMLElement>('[role="dialog"]')!
}
const writes = () => calls.filter((c) => c.method !== "GET")
const rowTitles = () => within(screen.getByRole("list", { name: "Tâches" })).getAllByRole("link").map((a) => a.getAttribute("data-task-id"))
const column = (id: string) => document.querySelector<HTMLElement>(`[data-column="${id}"]`)!
const card = (id: string) => document.querySelector<HTMLElement>(`[data-section="work-board"] [data-task-id="${id}"]`)!
const columnCards = (id: string) => [...column(id).querySelectorAll("[data-task-id]")].map((x) => x.getAttribute("data-task-id"))
const openMoves = (id: string) => {
  const toggle = within(card(id)).getByRole("button", { name: /^Déplacer…/ })
  fireEvent.click(toggle)
  return toggle
}
const dragHandle = (id: string) => card(id).querySelector<HTMLElement>('[data-action="board-drag"]')!
const dragTransfer = () => ({ setData: vi.fn(), effectAllowed: "none", dropEffect: "none" })

// jsdom has no Web Animations: the dialog and tabs wait for their transitions through it.
beforeEach(() => { location.hash = ""; Element.prototype.getAnimations ??= () => [] })
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

// jsdom has no native dialog methods. The browser pilot verifies top-layer, focus and Escape behavior.
const dialogInvoker = new WeakMap<HTMLDialogElement, HTMLElement | null>()
HTMLDialogElement.prototype.showModal ??= function () {
  dialogInvoker.set(this, document.activeElement as HTMLElement | null)
  this.open = true
  this.querySelector<HTMLElement>("textarea, [data-action='start-cancel']")?.focus()
}
HTMLDialogElement.prototype.close ??= function () {
  this.open = false
  dialogInvoker.get(this)?.focus()
  this.dispatchEvent(new Event("close"))
}

describe("Travail", () => {
  it("opens the four board columns by default, keeps genuine waits separate, and counts and filters by actor", async () => {
    const tasks = host((c) => c.path === "/api/v1/personas" ? { status: 200, body: { personas: [{ id: "budget" }, { id: "voyage" }, { id: "scout" }] } } : undefined)
    tasks.push(t("t-voyage", { assignee: { kind: "persona", id: "voyage" } }))
    await open("taches")
    expect(screen.getByRole("button", { name: "Tableau" }).getAttribute("aria-pressed")).toBe("true")
    expect(columnCards("todo")).toEqual(["t-mine", "t-blocked", "t-failed", "t-team", "t-ext", "t-voyage"])
    expect(columnCards("running")).toEqual(["t-running"])
    expect(columnCards("waiting")).toEqual(["t-waiting"])
    expect(columnCards("closed")).toEqual(["t-done", "t-cancelled"])
    expect(column("running").dataset.locked).toBe("true")
    expect(within(card("t-blocked")).getByText("Bloquée")).toBeTruthy()
    expect(within(card("t-failed")).getByText("Échouée")).toBeTruthy()
    expect(within(card("t-failed")).getByText("pour Ops")).toBeTruthy()
    expect(within(card("t-waiting")).getByText("Un événement")).toBeTruthy()
    expect(within(card("t-waiting")).getByText("pour Budget")).toBeTruthy()
    expect(within(card("t-voyage")).getByText("Voyage")).toBeTruthy()
    expect(screen.getByRole("button", { name: "Scout 0" })).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Budget 2" }))
    expect(columnCards("todo")).toEqual(["t-team", "t-ext"])
    expect(columnCards("waiting")).toEqual([])
    fireEvent.click(screen.getByRole("button", { name: "Vous 2" }))
    expect(columnCards("todo")).toEqual(["t-mine", "t-failed"])
    expect(columnCards("closed")).toEqual(["t-done", "t-cancelled"])
    expect(writes()).toEqual([])
  })

  it("shows the first four closed cards before showing all, including cancellations", async () => {
    const tasks = host()
    tasks.push(...[1, 2, 3, 4].map((n) => t(`old-${n}`, { state: "done" })))
    await open("taches")
    expect(columnCards("closed")).toEqual(["t-done", "t-cancelled", "old-1", "old-2"])
    fireEvent.click(screen.getByRole("button", { name: "Tout afficher · 6" }))
    expect(columnCards("closed")).toEqual(["t-done", "t-cancelled", "old-1", "old-2", "old-3", "old-4"])
    fireEvent.click(screen.getByRole("button", { name: "Afficher moins" }))
    expect(columnCards("closed")).toHaveLength(4)
    expect(writes()).toEqual([])
  })

  it("uses revision-checked drag and drop, refuses running and holds outside todo, and ignores external drops", async () => {
    host()
    await open("taches")
    const transfer = dragTransfer()
    fireEvent.drop(column("closed"), { dataTransfer: { getData: () => "t-mine" } })
    expect(writes()).toEqual([])
    for (const [task, id, hint] of [["t-mine", "running", /colonne des personas/], ["t-blocked", "waiting", /Seule une tâche à faire/]] as const) {
      fireEvent.dragStart(dragHandle(task), { dataTransfer: transfer })
      fireEvent.dragOver(column(id), { dataTransfer: transfer })
      expect(within(column(id)).getByText(hint)).toBeTruthy()
      expect(transfer.dropEffect).toBe("none")
      fireEvent.drop(column(id), { dataTransfer: transfer })
    }
    expect(writes()).toEqual([])
    fireEvent.dragStart(dragHandle("t-mine"), { dataTransfer: transfer })
    fireEvent.dragOver(column("closed"), { dataTransfer: transfer })
    expect(transfer.dropEffect).toBe("move")
    fireEvent.drop(column("closed"), { dataTransfer: transfer })
    expect(columnCards("todo")).toContain("t-mine")
    await settle()
    expect(columnCards("closed")).toContain("t-mine")
    expect(screen.getByText("« Payer la cantine » : terminée.")).toBeTruthy()
    expect(writes().map((c) => [c.method, c.path, c.headers["if-match"], JSON.parse(c.body!)])).toEqual([["PATCH", "/api/v1/tasks/t-mine", '"3"', { state: "done" }]])
  })

  it("offers a touch and keyboard move disclosure, restores focus, and explains locked cards", async () => {
    const tasks = host()
    tasks.push(t("t-incident", { kind: "incident" }))
    await open("taches")
    for (const [id, reason] of [["t-incident", /Seules les tâches ordinaires/], ["t-running", /liée à une conversation/], ["t-waiting", /arrivée de l’événement/]] as const) {
      expect(within(card(id)).getByText(reason)).toBeTruthy()
      expect(within(card(id)).queryByRole("button", { name: /^Déplacer/ })).toBeNull()
      expect(dragHandle(id)).toBeNull()
    }
    const toggle = openMoves("t-done")
    expect(toggle.getAttribute("aria-expanded")).toBe("true")
    const reopen = within(card("t-done")).getByRole("button", { name: "À faire : rouvrir" })
    reopen.focus()
    fireEvent.keyDown(reopen, { key: "Escape" })
    expect(toggle.getAttribute("aria-expanded")).toBe("false")
    expect(document.activeElement).toBe(toggle)
    fireEvent.click(toggle)
    fireEvent.click(reopen)
    await settle()
    expect(columnCards("todo")).toContain("t-done")
    expect(document.activeElement).toBe(within(card("t-done")).getByRole("link"))
    expect(dragHandle("t-failed")).toBeNull()
    openMoves("t-failed")
    expect(within(card("t-failed")).queryByRole("button", { name: "Fait : terminer" })).toBeNull()
    expect(within(card("t-failed")).getByRole("button", { name: "Relancer" })).toBeTruthy()
    expect(within(card("t-failed")).queryByRole("button", { name: /rouvrir/ })).toBeNull()
    fireEvent.click(within(card("t-failed")).getByRole("button", { name: "Fait : annuler la tâche" }))
    await settle()
    expect(columnCards("closed")).toContain("t-failed")
    expect(writes().map((c) => [c.headers["if-match"], JSON.parse(c.body!)])).toEqual([['"2"', { state: "todo" }], ['"0"', { state: "cancelled" }]])
  })

  it("does not retry a stale write and checks the current task even if the list reread failed", async () => {
    let failList = false
    const tasks = host((c) => failList && c.path.startsWith("/api/v1/tasks?") ? { status: 503 } : undefined)
    await open("taches")
    failList = true
    Object.assign(tasks.find((x) => x.id === "t-mine")!, { revision: 4, state: "waiting" })
    openMoves("t-mine")
    fireEvent.click(within(card("t-mine")).getByRole("button", { name: "Fait : terminer" }))
    await settle()
    expect(screen.getByRole("alert").textContent).toMatch(/a changé depuis sa lecture\. Rien n’a été déplacé/)
    expect(columnCards("todo")).toContain("t-mine")
    expect(within(card("t-mine")).queryByRole("button", { name: /^Déplacer/ })).toBeNull()
    fireEvent.click(screen.getByRole("button", { name: "Relire la tâche" }))
    await settle()
    expect(columnCards("waiting")).toContain("t-mine")
    expect(within(card("t-mine")).queryByRole("button", { name: /^Déplacer/ })).toBeNull()
    expect(writes()).toHaveLength(1)
    expect(writes()[0].headers["if-match"]).toBe('"3"')
  })

  it("lists open work with the owner's first, and filters by tab, state and assignee", async () => {
    host()
    await open("taches")
    expect(await screen.findByRole("heading", { level: 1, name: "Travail" })).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Liste" }))
    expect(screen.getByRole("tab", { name: "Ouvertes · 7" })).toBeTruthy()
    expect(screen.getByRole("tab", { name: "Terminées · 2" })).toBeTruthy()
    // The owner's task first, then what is stuck, then the team, then what is expected.
    expect(rowTitles()).toEqual(["t-mine", "t-blocked", "t-failed", "t-running", "t-team", "t-ext", "t-waiting"])
    expect(within(screen.getByRole("list", { name: "Tâches" })).getAllByRole("link")[0].getAttribute("href")).toBe("#taches/t-mine")
    fireEvent.click(screen.getByRole("tab", { name: "Terminées · 2" }))
    expect(rowTitles()).toEqual(["t-done", "t-cancelled"])
    fireEvent.change(screen.getByLabelText("État"), { target: { value: "blocked" } })
    expect(rowTitles()).toEqual(["t-blocked"])
    expect(screen.getByText(/Bloquée\. La raison dit ce qui manque/)).toBeTruthy()
    fireEvent.change(screen.getByLabelText("État"), { target: { value: "all" } })
    await waitFor(() => expect(screen.getByLabelText("Pour").querySelectorAll("option").length).toBe(6))
    fireEvent.change(screen.getByLabelText("Pour"), { target: { value: "persona:budget" } })
    expect(rowTitles()).toEqual(["t-team", "t-ext", "t-waiting"])
    expect(writes()).toEqual([])
  })

  it("creates a task for a persona with only the fields filled in, then opens its detail", async () => {
    host()
    await open("taches")
    fireEvent.click(await screen.findByRole("button", { name: "Ajouter une tâche" }))
    const box = await dialog()
    fireEvent.change(within(box).getByLabelText("Titre"), { target: { value: "Relancer le plombier" } })
    await waitFor(() => expect(within(box).getByLabelText("Pour").querySelectorAll("option").length).toBe(5))
    fireEvent.change(within(box).getByLabelText("Pour"), { target: { value: "persona:ops" } })
    fireEvent.change(within(box).getByLabelText("Catégorie"), { target: { value: "maison" } })
    expect(within(box).getByText(/ne démarre aucun travail par elle-même/)).toBeTruthy()
    fireEvent.click(within(box).getByRole("button", { name: "Ajouter", hidden: true }))
    await settle()
    const post = writes()[0]
    expect(post.path).toBe("/api/v1/tasks")
    expect(post.headers["x-bosco-request"]).toBe("1")
    expect(JSON.parse(post.body!)).toEqual({ title: "Relancer le plombier", category: "maison", assignee: "persona:ops" })
    expect(location.hash).toBe("#taches/t-new")
    expect(await screen.findByRole("heading", { level: 1, name: "Relancer le plombier" })).toBeTruthy()
  })

  it("shows each refused field of a creation and keeps what was typed", async () => {
    host((c) => (c.method === "POST" && c.path === "/api/v1/tasks" ? { status: 422, body: { code: "invalid", errors: [{ code: "invalid_task", path: "due_at", message: "in the past: give a date from today on" }] } } : undefined))
    await open("taches")
    fireEvent.click(await screen.findByRole("button", { name: "Ajouter une tâche" }))
    const box = await dialog()
    fireEvent.change(within(box).getByLabelText("Titre"), { target: { value: "Payer" } })
    fireEvent.change(within(box).getByLabelText("Catégorie"), { target: { value: "factures" } })
    fireEvent.change(within(box).getByLabelText(/Échéance/), { target: { value: "2099-01-01" } })
    fireEvent.click(within(box).getByRole("button", { name: "Ajouter", hidden: true }))
    await settle()
    expect(JSON.parse(writes()[0].body!)).toEqual({ title: "Payer", category: "factures", assignee: "owner", due_at: "2099-01-01" })
    expect(within(box).getByText("in the past: give a date from today on")).toBeTruthy()
    expect((within(box).getByLabelText("Titre") as HTMLInputElement).value).toBe("Payer")
    expect(location.hash).toBe("#taches")
  })

  it("edits and reassigns a task sending only the changed fields, at its revision", async () => {
    host()
    await open("taches/t-mine")
    expect(await screen.findByRole("heading", { level: 1, name: "Payer la cantine" })).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Modifier" }))
    const form = screen.getByRole("form", { name: "Modifier la tâche" })
    expect((within(form).getByLabelText("Échéance") as HTMLInputElement).value).toBe("2099-12-18")
    fireEvent.change(within(form).getByLabelText("Titre"), { target: { value: "Payer la cantine de décembre" } })
    await waitFor(() => expect(within(form).getByLabelText("Pour").querySelectorAll("option").length).toBe(5))
    fireEvent.change(within(form).getByLabelText("Pour"), { target: { value: "persona:budget" } })
    expect(within(form).getByText(/cela ne démarre aucun travail par soi-même/)).toBeTruthy()
    fireEvent.click(within(form).getByRole("button", { name: "Enregistrer" }))
    await settle()
    const patch = writes()[0]
    expect([patch.method, patch.path, patch.headers["if-match"], patch.headers["x-bosco-request"]]).toEqual(["PATCH", "/api/v1/tasks/t-mine", '"3"', "1"])
    // The due date, category and description were left alone: not sent.
    expect(JSON.parse(patch.body!)).toEqual({ title: "Payer la cantine de décembre", assignee: "persona:budget" })
    expect(screen.getByRole("status").textContent).toBe("Enregistré : titre, destinataire.")
    expect(screen.getByText("Pour Budget")).toBeTruthy()
    // Removing the due date sends null, and only that.
    fireEvent.click(screen.getByRole("button", { name: "Modifier" }))
    fireEvent.click(screen.getByRole("button", { name: "Sans échéance" }))
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(JSON.parse(writes()[1].body!)).toEqual({ due_at: null })
    expect(writes()[1].headers["if-match"]).toBe('"4"')
  })

  it("keeps the draft when the task moved since it was read, and saves it on the new revision without undoing the other change", async () => {
    const tasks = host()
    await open("taches/t-mine")
    fireEvent.click(await screen.findByRole("button", { name: "Modifier" }))
    fireEvent.change(screen.getByLabelText("Titre"), { target: { value: "Payer la cantine (janvier)" } })
    // Someone else changes the category meanwhile.
    Object.assign(tasks.find((x) => x.id === "t-mine")!, { category: "école", revision: 4 })
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(screen.getByRole("alert").textContent).toMatch(/La tâche a changé depuis sa lecture : rien n’a été écrit\. Vos modifications sont gardées/)
    expect((screen.getByLabelText("Titre") as HTMLInputElement).value).toBe("Payer la cantine (janvier)")
    fireEvent.click(screen.getByRole("button", { name: "Relire la tâche" }))
    await settle()
    expect((screen.getByLabelText("Titre") as HTMLInputElement).value).toBe("Payer la cantine (janvier)")
    expect((screen.getByLabelText("Catégorie") as HTMLInputElement).value).toBe("école")
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    const last = writes().at(-1)!
    expect(last.headers["if-match"]).toBe('"4"')
    expect(JSON.parse(last.body!)).toEqual({ title: "Payer la cantine (janvier)" })
  })

  it("finishes, reopens and cancels with the state alone, and says why a move was refused", async () => {
    host((c) => (c.method === "PATCH" && c.path === "/api/v1/tasks/t-blocked" && c.body?.includes("cancelled") ? { status: 409, body: { code: "transition_refused", errors: [{ code: "transition_refused", path: "", message: "a task cannot go from blocked to cancelled" }] } } : undefined))
    await open("taches/t-done")
    fireEvent.click(await screen.findByRole("button", { name: "Rouvrir" }))
    await settle()
    expect(JSON.parse(writes()[0].body!)).toEqual({ state: "todo" })
    expect(screen.getByRole("status").textContent).toBe("« Classer les relevés » : à faire.")
    fireEvent.click(screen.getByRole("button", { name: "Terminer" }))
    await settle()
    expect(JSON.parse(writes()[1].body!)).toEqual({ state: "done" })
    await go("taches/t-blocked")
    expect(await screen.findByText("Il faut une photo d’identité récente.")).toBeTruthy()
    expect(screen.getByText("mail:abc")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Annuler la tâche" }))
    await settle()
    expect(screen.getByRole("alert").textContent).toBe("Refusé : a task cannot go from blocked to cancelled.")
  })

  it("offers no change on a running task or an incident, and says why", async () => {
    const tasks = host()
    tasks.push(t("t-incident", { kind: "incident", assignee: { kind: "persona", id: "ops" } }))
    await open("taches/t-running")
    expect(await screen.findByText(/appartient à sa conversation ou à l’événement qu’elle attend/)).toBeTruthy()
    expect(screen.queryByRole("button", { name: /Terminer|Modifier|Annuler la tâche|Rouvrir/ })).toBeNull()
    await go("taches/t-incident")
    expect(await screen.findByText(/Incident ne se modifie pas d’ici/)).toBeTruthy()
    expect(screen.queryByRole("button", { name: /Terminer|Modifier/ })).toBeNull()
  })

  it("closes an incident assigned to the owner, and leaves a persona's as it is", async () => {
    const tasks = host()
    tasks.push(t("i-mine", { title: "Bosco restauré", kind: "incident", creator: { kind: "effect_recovery" }, revision: 4 }),
      t("i-coord", { title: "Effect outcome unknown", kind: "incident", assignee: { kind: "persona", id: "bosco" }, creator: { kind: "effect_recovery" } }))
    await open("taches/i-mine")
    const finish = await screen.findByRole("button", { name: "Terminer" })
    expect(screen.queryByRole("button", { name: /Modifier|Annuler la tâche|Mettre en attente|Lancer/ })).toBeNull()
    fireEvent.click(finish)
    await settle()
    expect(writes()).toHaveLength(1)
    expect(writes()[0]).toMatchObject({ method: "POST", path: "/api/v1/tasks/i-mine/done", body: null })
    expect(writes()[0].headers["if-match"]).toBe('"4"')
    expect(screen.getByRole("status").textContent).toBe("« Bosco restauré » : terminée.")
    expect(screen.queryByRole("button", { name: /Terminer|Rouvrir/ })).toBeNull()
    await go("taches/i-coord")
    expect(await screen.findByText(/Incident ne se modifie pas d’ici/)).toBeTruthy()
    expect(screen.queryByRole("button", { name: /Terminer/ })).toBeNull()
  })

  it("says so when an incident changed before it was closed", async () => {
    const tasks = host()
    tasks.push(t("i-mine", { title: "Bosco restauré", kind: "incident", revision: 4 }))
    await open("taches/i-mine")
    const finish = await screen.findByRole("button", { name: "Terminer" })
    tasks.at(-1)!.revision = 5
    fireEvent.click(finish)
    await settle()
    expect(screen.getByRole("alert").textContent).toContain("La tâche a changé depuis sa lecture")
  })

  it("says the outcome is unknown when the answer to closing an incident is lost", async () => {
    const tasks = host((c) => { if (c.path.endsWith("/done")) throw new TypeError("connection lost"); return undefined })
    tasks.push(t("i-mine", { title: "Bosco restauré", kind: "incident" }))
    await open("taches/i-mine")
    fireEvent.click(await screen.findByRole("button", { name: "Terminer" }))
    await settle()
    expect(screen.getByRole("alert").textContent).toContain("Résultat inconnu")
  })

  it("shows outside text as an observation and goes back where the owner came from", async () => {
    host()
    await open("taches/t-ext")
    expect(await screen.findByText("Provenance")).toBeTruthy()
    expect(screen.getByText("une source externe : montrée comme une observation")).toBeTruthy()
    // Opened directly: back to the board.
    const back = () => document.querySelector('[data-action="task-back"]')!
    expect([back().textContent, back().getAttribute("href")]).toEqual(["Travail", "#taches"])
    await go("aujourdhui")
    expect(await screen.findByRole("link", { name: "Payer la cantine" })).toBeTruthy()
    await go("taches/t-mine")
    expect([back().textContent, back().getAttribute("href")]).toEqual(["Retour à Aujourd’hui", "#aujourdhui"])
  })
})

describe("Manual task waits", () => {
  const waitDialog = () => screen.getByRole("dialog")
  const reason = () => within(waitDialog()).getByLabelText("Motif de l’attente") as HTMLTextAreaElement
  const writeReason = (value: string) => fireEvent.change(reason(), { target: { value } })
  const submitReason = () => fireEvent.submit(within(waitDialog()).getByRole("form"))
  const waitOnBoard = (id: string) => {
    openMoves(id)
    fireEvent.click(within(card(id)).getByRole("button", { name: "En attente : saisir un motif" }))
  }
  const sent = () => writes().map((c) => [c.headers["if-match"], JSON.parse(c.body!)])

  it("puts a persona task on hold from the move menu, saves once, and edits its reason on the board", async () => {
    host()
    await open("taches")
    waitOnBoard("t-team")
    expect(document.activeElement).toBe(reason())
    expect(writes()).toHaveLength(0)
    for (const bad of ["   ", "retour\nprévu", "a\tb", "a\u2028b", "🙂".repeat(201)]) {
      writeReason(bad)
      submitReason()
      expect(reason().getAttribute("aria-invalid")).toBe("true")
    }
    expect(writes()).toHaveLength(0)
    writeReason(`  ${"🙂".repeat(200)}  `)
    act(() => { submitReason(); submitReason() })
    await settle()
    expect(sent()).toEqual([['"0"', { state: "waiting", waiting_for: "🙂".repeat(200) }]])
    expect(columnCards("waiting")).toContain("t-team")
    expect(within(card("t-team")).getByText(/Attente manuelle/)).toBeTruthy()
    expect(document.activeElement).toBe(within(card("t-team")).getByRole("link"))
    fireEvent.click(within(card("t-team")).getByRole("button", { name: "Modifier le motif" }))
    expect(reason().value).toBe("🙂".repeat(200))
    writeReason("Relire les devis")
    submitReason()
    await settle()
    expect(sent()[1]).toEqual(['"1"', { state: "waiting", waiting_for: "Relire les devis" }])
    expect(within(card("t-team")).getByText(/Relire les devis/)).toBeTruthy()
    openMoves("t-team")
    fireEvent.click(within(card("t-team")).getByRole("button", { name: "À faire : remettre à faire" }))
    await settle()
    expect(sent()[2]).toEqual(['"2"', { state: "todo" }])
    expect(columnCards("todo")).toContain("t-team")
    expect(within(card("t-team")).queryByText(/Relire les devis/)).toBeNull()
  })

  it("opens the same dialog on drop and dismisses without writing from the button or native cancel", async () => {
    host()
    await open("taches")
    const transfer = dragTransfer()
    fireEvent.dragStart(dragHandle("t-mine"), { dataTransfer: transfer })
    fireEvent.dragOver(column("waiting"), { dataTransfer: transfer })
    expect(transfer.dropEffect).toBe("move")
    fireEvent.drop(column("waiting"), { dataTransfer: transfer })
    writeReason("Ne rien envoyer")
    fireEvent.click(within(waitDialog()).getByRole("button", { name: "Annuler" }))
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    expect(document.activeElement).toBe(within(card("t-mine")).getByRole("link"))
    waitOnBoard("t-mine")
    expect(reason().value).toBe("")
    // jsdom does not translate the Escape key into a dialog close request.
    const box = waitDialog() as HTMLDialogElement
    expect(fireEvent(box, new Event("cancel", { cancelable: true }))).toBe(true)
    act(() => box.close())
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    expect(writes()).toEqual([])
    expect(columnCards("todo")).toContain("t-mine")
  })

  it.each([['Remettre à faire', 'todo'], ['Terminer', 'done'], ['Annuler la tâche', 'cancelled']])("holds and edits in detail, then releases via %s", async (label, state) => {
    host()
    await open("taches/t-mine")
    fireEvent.click(await screen.findByRole("button", { name: "Mettre en attente" }))
    writeReason("Réponse de la mairie")
    submitReason()
    await settle()
    expect(screen.getByText("Réponse de la mairie").getAttribute("data-section")).toBe("wait-reason")
    fireEvent.click(screen.getByRole("button", { name: "Modifier le motif" }))
    expect(reason().value).toBe("Réponse de la mairie")
    writeReason("Deuxième réponse")
    submitReason()
    await settle()
    fireEvent.click(screen.getByRole("button", { name: label }))
    await settle()
    expect(sent()).toEqual([
      ['"3"', { state: "waiting", waiting_for: "Réponse de la mairie" }],
      ['"4"', { state: "waiting", waiting_for: "Deuxième réponse" }],
      ['"5"', { state }],
    ])
    expect(screen.queryByText("Deuxième réponse")).toBeNull()
  })

  it("keeps a stale edit draft, compares the latest reason and waits for an explicit retry", async () => {
    const task = host().find((x) => x.id === "t-mine")!
    Object.assign(task, { state: "waiting", wait_reason: "Ancien motif" })
    await open("taches/t-mine")
    fireEvent.click(screen.getByRole("button", { name: "Modifier le motif" }))
    writeReason("Mon motif")
    Object.assign(task, { revision: 4, wait_reason: "Motif enregistré ailleurs" })
    submitReason()
    await settle()
    expect(within(waitDialog()).getByRole("alert").textContent).toMatch(/Rien n’a été écrit/)
    expect(reason().value).toBe("Mon motif")
    submitReason()
    expect(writes()).toHaveLength(1)
    fireEvent.click(within(waitDialog()).getByRole("button", { name: "Relire la tâche" }))
    await settle()
    expect(within(waitDialog()).getByText(/Motif actuel : Motif enregistré ailleurs/)).toBeTruthy()
    expect(reason().value).toBe("Mon motif")
    expect(writes()).toHaveLength(1)
    submitReason()
    await settle()
    expect(sent()[1]).toEqual(['"4"', { state: "waiting", waiting_for: "Mon motif" }])
  })

  it("shows a workflow wait's structured pairs on the board and in detail, and hides an old raw wait", async () => {
    const tasks = host()
    tasks.push(
      t("t-pairs", { title: "Facture EDF", state: "waiting", creator: { kind: "workflow", id: "budget" }, provenance: "workflow",
        waiting_pairs: { reference: "F-2026-118", supplier: "EDF" } }),
      t("t-manual", { title: "Attente manuelle", state: "waiting", wait_reason: "Relire le devis" }),
      t("t-oldwait", { title: "Ancienne attente", state: "done", waiting_for: { reference: "F-0" } }),
    )
    await open("taches")
    expect(card("t-pairs").querySelector('[data-section="waiting-pairs"]')?.textContent)
      .toContain("En attente de : reference = F-2026-118, supplier = EDF")
    expect(card("t-pairs").querySelector('[data-section="wait-reason"]')).toBeNull()
    expect(card("t-manual").querySelector('[data-section="wait-reason"]')?.textContent).toContain("Attente manuelle : Relire le devis")
    expect(card("t-manual").querySelector('[data-section="waiting-pairs"]')).toBeNull()

    await go("taches/t-pairs")
    const detailPairs = document.querySelector<HTMLElement>('[data-section="waiting-pairs"]')!
    expect(screen.getByText("En attente de")).toBeTruthy()
    expect(detailPairs.textContent).toContain("reference")
    expect(detailPairs.textContent).toContain("F-2026-118")
    expect(detailPairs.textContent).toContain("supplier")
    expect(detailPairs.textContent).toContain("EDF")
    expect(detailPairs.textContent).not.toContain('"reference"')

    await go("taches/t-manual")
    expect(document.querySelector('[data-section="wait-reason"]')?.textContent).toBe("Relire le devis")
    expect(screen.queryByText("En attente de")).toBeNull()
    expect(document.querySelector('[data-section="waiting-pairs"]')).toBeNull()

    await go("taches/t-oldwait")
    expect(screen.queryByText("En attente de")).toBeNull()
    expect(document.querySelector('[data-section="waiting-pairs"]')).toBeNull()
    expect(screen.queryByText(/F-0|kind : receipt/)).toBeNull()
  })

  it("keeps the board draft but does not overwrite a new automatic wait, and excludes incidents", async () => {
    const tasks = host()
    tasks.push(t("t-incident", { kind: "incident" }))
    await open("taches")
    expect(within(card("t-waiting")).getByText(/Attente automatique/)).toBeTruthy()
    for (const id of ["t-waiting", "t-running", "t-incident"]) {
      expect(within(card(id)).queryByRole("button", { name: /Déplacer|Modifier le motif/ })).toBeNull()
    }
    waitOnBoard("t-mine")
    writeReason("Motif conservé")
    Object.assign(tasks.find((x) => x.id === "t-mine")!, { state: "waiting", revision: 4 })
    submitReason()
    await settle()
    fireEvent.click(within(waitDialog()).getByRole("button", { name: "Relire la tâche" }))
    await settle()
    expect(within(waitDialog()).getByRole("status").textContent).toMatch(/Cette action n’est plus possible/)
    expect(reason().value).toBe("Motif conservé")
    submitReason()
    expect(writes()).toHaveLength(1)
    fireEvent.click(within(waitDialog()).getByRole("button", { name: "Annuler" }))
    await waitFor(() => expect(columnCards("waiting")).toContain("t-mine"))
    expect(within(card("t-mine")).queryByRole("button", { name: /Déplacer|Modifier le motif/ })).toBeNull()
    await go("taches/t-waiting")
    expect(await screen.findByText("kind : receipt")).toBeTruthy()
    expect(screen.getByText(/Attente automatique/)).toBeTruthy()
    expect(screen.queryByRole("button", { name: /Mettre en attente|Modifier le motif|Remettre à faire|Terminer|Annuler la tâche/ })).toBeNull()
  })
})

describe("Workflow task waits", () => {
  const sent = () => writes().map((c) => [c.headers["if-match"], JSON.parse(c.body!)])
  const workflowWait = (id: string) => t(id, { title: "Facture EDF", state: "waiting", creator: { kind: "workflow", id: "budget" }, provenance: "workflow",
    waiting_pairs: { reference: "F-2026-118", supplier: "EDF" } })

  it("offers the owner's three moves on the board and sends the done request", async () => {
    host().push(workflowWait("t-pairs"))
    await open("taches")
    const waitCard = card("t-pairs")
    expect(waitCard.querySelector('[data-section="waiting-pairs"]')?.textContent)
      .toContain("En attente de : reference = F-2026-118, supplier = EDF")
    expect(within(waitCard).queryByText(/Attente automatique/)).toBeNull()
    expect(dragHandle("t-pairs")).toBeTruthy()
    openMoves("t-pairs")
    const moves = [...waitCard.querySelectorAll<HTMLButtonElement>("[data-move]")].map((b) => [b.dataset.move, b.textContent])
    expect(moves).toEqual([
      ["done", "Fait : terminer"],
      ["todo", "À faire : remettre à faire"],
      ["cancelled", "Fait : annuler la tâche"],
    ])
    fireEvent.click(within(waitCard).getByRole("button", { name: "Fait : terminer" }))
    await settle()
    expect(sent()).toEqual([['"0"', { state: "done" }]])
    expect(columnCards("closed")).toContain("t-pairs")
    expect(within(card("t-pairs")).queryByText(/reference = F-2026-118/)).toBeNull()
  })

  it("shows the three actions and the owner note in detail, and keeps the locked sentence for a plain automatic wait", async () => {
    host().push(workflowWait("t-pairs"))
    await open("taches/t-pairs")
    expect(await screen.findByText("En attente de")).toBeTruthy()
    expect(screen.getByText("Un workflow peut clore cette tâche quand ce qu’elle attend arrive. Vous pouvez aussi la terminer ou l’annuler vous-même.")).toBeTruthy()
    for (const name of ["Terminer", "Remettre à faire", "Annuler la tâche"]) expect(screen.getByRole("button", { name })).toBeTruthy()
    expect(screen.queryByRole("button", { name: /Mettre en attente|Modifier le motif|^Modifier$/ })).toBeNull()
    fireEvent.click(screen.getByRole("button", { name: "Terminer" }))
    await settle()
    expect(sent()).toEqual([['"0"', { state: "done" }]])

    await go("taches/t-waiting")
    expect(await screen.findByText(/appartient à sa conversation ou à l’événement qu’elle attend/)).toBeTruthy()
    expect(screen.queryByRole("button", { name: /Terminer|Remettre à faire|Annuler la tâche|Modifier/ })).toBeNull()
    await go("taches")
    expect(within(card("t-waiting")).getByText("Attente automatique : cette tâche ne bouge qu’à l’arrivée de l’événement qu’elle attend.")).toBeTruthy()
    expect(within(card("t-waiting")).queryByRole("button", { name: /^Déplacer…/ })).toBeNull()
  })
})

describe("Automatic task reporting", () => {
  it("offers launch on a workflow-created todo task and a reopened scheduled_task task", async () => {
    const tasks = host()
    tasks.push(t("wf-start", { title: "Tâche de workflow", assignee: { kind: "persona", id: "budget" }, creator: { kind: "workflow", id: "budget" } }),
      t("detail-scheduled-task", { title: "Tâche programmée", assignee: { kind: "persona", id: "budget" }, data: { scheduled_task_id: "m-1" } }))
    await open("taches")
    expect(within(card("wf-start")).getByRole("button", { name: /^Lancer/ })).toBeTruthy()
    await go("taches/wf-start")
    expect(await screen.findByRole("button", { name: "Lancer" })).toBeTruthy()
    await go("taches/detail-scheduled-task")
    expect(await screen.findByRole("heading", { level: 1, name: "Tâche programmée" })).toBeTruthy()
    expect(await screen.findByRole("button", { name: "Lancer" })).toBeTruthy()
  })

  it("allows manual reruns and treats workflow scheduled_task_id as data", async () => {
    const tasks = host()
    for (const kind of ["owner", "workflow"] as const) {
      tasks.push(t(`rerun-${kind}`, {
        title: `Rerun ${kind}`,
        category: kind === "owner" ? "scheduled_task" : "test",
        creator: { kind, id: kind === "owner" ? null : "budget" },
        assignee: { kind: "persona", id: "budget" },
        data: { scheduled_task_id: "rent" },
      }))
    }
    await open("taches")
    for (const kind of ["owner", "workflow"]) {
      await go(`taches/rerun-${kind}`)
      expect(await screen.findByRole("button", { name: "Lancer" })).toBeTruthy()
    }
  })

  it.each([
    ["board", "Lancée automatiquement"],
    ["owner", "Lancée par vous"],
    ["scheduled_task", "Lancée par une tâche programmée"],
    ["bosco", "Confiée par Bosco"],
  ] as const)("says who started a running task (%s) on the board card and in its detail", async (startedBy, words) => {
    const tasks = host()
    const task = t(`run-${startedBy}`, { title: `Tâche ${startedBy}`, state: "running", assignee: { kind: "persona", id: "budget" }, started_by: startedBy })
    tasks.push(task)
    await open("taches")
    expect(card(task.id).querySelector('[data-section="started-by"]')?.textContent).toBe(words)
    await go(`taches/${task.id}`)
    await screen.findByRole("heading", { level: 1, name: task.title })
    const detail = document.querySelector("article")!
    expect(detail.querySelector('[data-section="started-by"]')?.textContent).toBe(words)
  })

  it.each([
    ["workflow_task", "créée par un workflow : à lancer à la main"],
    ["not_served", "persona non servi par cette instance"],
    ["switched_off", "désactivé pour ce persona"],
    ["paused", "persona en pause"],
    ["total_bound", "nombre maximal de tâches automatiques en cours atteint"],
    ["persona_busy", "ce persona a déjà une tâche automatique en cours"],
    ["hourly_bound", "limite horaire atteinte pour ce persona"],
    ["queued", "en file : démarre au prochain passage"],
  ] as const)("says why an automatic task waits (%s) on its detail", async (code, words) => {
    const tasks = host()
    const task = t(`hold-${code}`, { title: `Attente ${code}`, state: "todo", assignee: { kind: "persona", id: "budget" }, auto_hold: code })
    tasks.push(task)
    await open(`taches/${task.id}`)
    await screen.findByRole("heading", { level: 1, name: task.title })
    const line = document.querySelector<HTMLElement>('[data-section="auto-hold"]')!
    expect(line.textContent).toBe(`Lancement automatique : ${words}`)
    if (code === "switched_off") expect(within(line).getByRole("link", { name: words }).getAttribute("href")).toBe("#personas/budget")
  })

  it("shows the switched-off hold reason on a marked workflow task", async () => {
    const tasks = host()
    const task = t("hold-wf-off", { title: "Tâche workflow automatique", state: "todo", assignee: { kind: "persona", id: "budget" },
      creator: { kind: "workflow", id: "budget" }, provenance: "workflow", auto_start: true, auto_hold: "switched_off" })
    tasks.push(task)
    await open(`taches/${task.id}`)
    await screen.findByRole("heading", { level: 1, name: task.title })
    const line = document.querySelector<HTMLElement>('[data-section="auto-hold"]')!
    expect(line.textContent).toBe("Lancement automatique : désactivé pour ce persona")
    expect(within(line).getByRole("link", { name: "désactivé pour ce persona" }).getAttribute("href")).toBe("#personas/budget")
  })

  it("does not show a block reason on a finished task that still stores one", async () => {
    const tasks = host()
    tasks.push(t("t-done-reason", { title: "Ancienne tâche bloquée", state: "done", block_reason: "Ancien motif" }))
    await open("taches/t-done-reason")
    expect(await screen.findByRole("heading", { level: 1, name: "Ancienne tâche bloquée" })).toBeTruthy()
    expect(screen.queryByText("Ancien motif")).toBeNull()
    expect(screen.queryByText("Bloquée parce que")).toBeNull()
  })

  it("shows the requested Telegram result on a task's detail only when asked", async () => {
    const tasks = host()
    const marked = t("t-asked", { title: "Tâche avec résultat demandé", result_request: true })
    const plain = t("t-plain-result", { title: "Tâche sans résultat demandé" })
    tasks.push(marked, plain)
    await open(`taches/${marked.id}`)
    await screen.findByRole("heading", { level: 1, name: marked.title })
    const line = document.querySelector<HTMLElement>('[data-section="result-request"]')!
    expect(line.textContent).toBe("Résultat demandé sur Telegram")
    await go(`taches/${plain.id}`)
    await screen.findByRole("heading", { level: 1, name: plain.title })
    expect(document.querySelector('[data-section="result-request"]')).toBeNull()
  })
})

describe("Explicit task launch", () => {
  const assigned = { kind: "persona", id: "budget" }
  const startCalls = () => writes().filter((c) => c.path.endsWith("/start"))
  const relaunchCalls = () => writes().filter((c) => c.path.endsWith("/relaunch"))
  const launchBox = () => within(screen.getByRole("dialog", { name: /Lancer avec/ }))
  const confirm = () => launchBox().getByRole<HTMLButtonElement>("button", { name: "Lancer" })
  const detailStart = () => screen.findByRole("button", { name: "Lancer" })

  it("offers launch for assigned work whatever its creator, and cancels without writing", async () => {
    const tasks = host()
    tasks.push(t("startable", { title: "Expliquer le devis", description: "Relire les frais récurrents", assignee: assigned }),
      t("unserved", { assignee: { kind: "persona", id: "away" } }),
      t("automatic", { assignee: assigned, creator: { kind: "workflow" } }), t("incident", { assignee: assigned, kind: "incident" }))
    await open("taches")
    for (const id of ["t-mine", "t-running", "t-waiting", "unserved", "incident"]) {
      expect(within(card(id)).queryByRole("button", { name: /^Lancer/ })).toBeNull()
    }
    for (const id of ["t-team", "automatic"]) {
      expect(within(card(id)).getByRole("button", { name: /^Lancer/ })).toBeTruthy()
    }
    fireEvent.click(within(card("startable")).getByRole("button", { name: /^Lancer/ }))
    await waitFor(() => expect(confirm().disabled).toBe(false))
    expect(launchBox().getByText("Relire les frais récurrents")).toBeTruthy()
    expect(launchBox().getByText(/modèle de ce persona en arrière-plan/)).toBeTruthy()
    expect(document.activeElement).toBe(launchBox().getByRole("button", { name: "Annuler" }))
    fireEvent.click(launchBox().getByRole("button", { name: "Annuler" }))
    expect(screen.queryByRole("dialog")).toBeNull()
    expect(writes()).toEqual([])
  })

  it("starts once on the board with the exact empty-body request and follows the same card to blocked", async () => {
    const tasks = host()
    const task = t("startable", { title: "Vérifier les frais", assignee: assigned, revision: 7 })
    tasks.push(task)
    await open("taches")
    fireEvent.click(within(card(task.id)).getByRole("button", { name: /^Lancer/ }))
    await waitFor(() => expect(confirm().disabled).toBe(false))
    const button = confirm()
    act(() => { fireEvent.click(button); fireEvent.click(button) })
    await settle()
    expect(startCalls()).toHaveLength(1)
    expect(startCalls()[0]).toMatchObject({ method: "POST", path: "/api/v1/tasks/startable/start", body: null, headers: { "if-match": '"7"', "x-bosco-request": "1" } })
    expect(columnCards("running")).toContain(task.id)
    expect(within(card(task.id)).queryByRole("button", { name: /^Lancer|^Déplacer/ })).toBeNull()
    Object.assign(task, { revision: 9, state: "blocked", block_reason: "Une autorisation est nécessaire.", evidence: ["conversation:budget/01ARZ3NDEKTSV4RRFFQ69G5FAV"] })
    await waitFor(() => expect(columnCards("todo")).toContain(task.id), { timeout: 2500 })
    expect(within(card(task.id)).getByText("Bloquée")).toBeTruthy()
    await go(`taches/${task.id}`)
    expect(await screen.findByText("Une autorisation est nécessaire.")).toBeTruthy()
    expect(screen.getByRole("link", { name: "Conversation de Budget" }).getAttribute("href")).toBe("#conversation/budget/01ARZ3NDEKTSV4RRFFQ69G5FAV")
    expect(startCalls()).toHaveLength(1)
  })

  it("follows launch in detail and shows the server answer and conversation evidence", async () => {
    const task = host().find((x) => x.id === "t-mine")!
    task.assignee = assigned
    await open("taches/t-mine")
    fireEvent.click(await detailStart())
    fireEvent.click(confirm())
    await settle()
    expect(screen.getByText(/Budget travaille en arrière-plan/)).toBeTruthy()
    Object.assign(task, { state: "done", revision: 5, result: { answer: "Les frais sont corrects." }, evidence: ["conversation:budget/01ARZ3NDEKTSV4RRFFQ69G5FAW"] })
    expect(await screen.findByText("Les frais sont corrects.", {}, { timeout: 2500 })).toBeTruthy()
    expect(screen.getByRole("link", { name: "Conversation de Budget" }).getAttribute("href")).toBe("#conversation/budget/01ARZ3NDEKTSV4RRFFQ69G5FAW")
    expect(startCalls()).toHaveLength(1)
  })

  it("shows a real turn failure and does not retry the dispatch", async () => {
    const task = host().find((x) => x.id === "t-mine")!
    task.assignee = assigned
    await open("taches/t-mine")
    fireEvent.click(await detailStart())
    fireEvent.click(confirm())
    await settle()
    Object.assign(task, { state: "failure", revision: 5, result: { error: "Modèle inaccessible." } })
    expect(await screen.findByText("Modèle inaccessible.", {}, { timeout: 2500 })).toBeTruthy()
    expect(screen.queryByRole("link", { name: "Conversation de Budget" })).toBeNull()
    expect(screen.getByRole("button", { name: "Relancer" })).toBeTruthy()
    expect(screen.queryByRole("button", { name: "Rouvrir" })).toBeNull()
    expect(startCalls()).toHaveLength(1)
  })

  it("offers Relancer on the board for a failed persona task and opens the same confirmation window", async () => {
    host()
    await open("taches")
    openMoves("t-failed")
    expect(within(card("t-failed")).queryByRole("button", { name: /rouvrir/ })).toBeNull()
    fireEvent.click(within(card("t-failed")).getByRole("button", { name: "Relancer" }))
    await waitFor(() => expect(confirm().disabled).toBe(false))
    expect(launchBox().getByText(/modèle de ce persona en arrière-plan/)).toBeTruthy()
    expect(writes()).toEqual([])
    fireEvent.click(launchBox().getByRole("button", { name: "Annuler" }))
    await settle()
    expect(screen.queryByRole("dialog")).toBeNull()
    expect(writes()).toEqual([])
  })

  it("never offers to relaunch work given to an outside agent", async () => {
    host().push(t("t-agent", { title: "Ranger l’étagère", category: "agent", state: "failure", assignee: { kind: "persona", id: "bosco" }, agent: { id: "helper", name: "Helper" } }))
    await open("taches")
    openMoves("t-agent")
    expect(within(card("t-agent")).queryByRole("button", { name: "Relancer" })).toBeNull()
    await go("taches/t-agent")
    expect(screen.queryByRole("button", { name: "Relancer" })).toBeNull()
    expect(screen.queryByText(/vous pouvez la relancer/)).toBeNull()
  })

  it("relaunches a failed persona task only after the owner confirms the start", async () => {
    const task = host().find((x) => x.id === "t-mine")!
    Object.assign(task, { assignee: assigned, state: "failure", revision: 5, result: { error: "Modèle inaccessible." } })
    await open("taches/t-mine")
    expect(await screen.findByText("Modèle inaccessible.")).toBeTruthy()
    const before = JSON.stringify(task)
    expect(writes()).toEqual([])
    fireEvent.click(screen.getByRole("button", { name: "Relancer" }))
    await settle()
    expect(writes()).toEqual([])
    expect(task.state).toBe("failure")
    expect(task.revision).toBe(5)
    expect(JSON.stringify(task)).toBe(before)
    fireEvent.click(launchBox().getByRole("button", { name: "Annuler" }))
    await settle()
    expect(screen.queryByRole("dialog")).toBeNull()
    expect(writes()).toEqual([])
    expect(JSON.stringify(task)).toBe(before)
    fireEvent.click(screen.getByRole("button", { name: "Relancer" }))
    await settle()
    const button = confirm()
    expect(button.disabled).toBe(false)
    act(() => { fireEvent.click(button); fireEvent.click(button); fireEvent.click(button) })
    await settle()
    expect(writes().map((c) => [c.method, c.path, c.body, c.headers["if-match"]])).toEqual([
      ["POST", "/api/v1/tasks/t-mine/relaunch", null, '"5"'],
    ])
    expect(relaunchCalls()).toHaveLength(1)
    expect(relaunchCalls()[0]).toMatchObject({ headers: { "x-bosco-request": "1" } })
    expect(startCalls()).toHaveLength(0)
    expect(task.state).toBe("running")
    expect(task.revision).toBe(6)
    expect(screen.getByText(/Budget travaille en arrière-plan/)).toBeTruthy()
    Object.assign(task, { state: "done", revision: 7, result: { answer: "Relancée." }, evidence: ["conversation:budget/01ARZ3NDEKTSV4RRFFQ69G5FAX"] })
    expect(await screen.findByText("Relancée.", {}, { timeout: 2500 })).toBeTruthy()
    expect(relaunchCalls()).toHaveLength(1)
  })

  it("cancels a relaunch without writing and leaves the failed card, reason and revision unchanged", async () => {
    const task = host().find((x) => x.id === "t-mine")!
    Object.assign(task, { assignee: assigned, state: "failure", revision: 5, result: { error: "Modèle inaccessible." } })
    await open("taches/t-mine")
    expect(await screen.findByText("Modèle inaccessible.")).toBeTruthy()
    const before = JSON.stringify(task)
    fireEvent.click(screen.getByRole("button", { name: "Relancer" }))
    await settle()
    expect(confirm()).toBeTruthy()
    fireEvent.click(launchBox().getByRole("button", { name: "Annuler" }))
    await settle()
    expect(screen.queryByRole("dialog")).toBeNull()
    expect(writes()).toEqual([])
    expect(JSON.stringify(task)).toBe(before)
    expect(screen.getByText("Modèle inaccessible.")).toBeTruthy()
    expect(screen.getByRole("region", { name: "Échec" })).toBeTruthy()
    expect(screen.getByRole("button", { name: "Relancer" })).toBeTruthy()
  })

  describe("interrupted attempts", () => {
    const conversation = "conversation:budget/01ARZ3NDEKTSV4RRFFQ69G5FAX"
    const unknown = { attempt: 2, outcome: "outcome_unknown", incident_id: "persona-attempt:t-mine:2",
      uncertain_calls: [{ tool: "commande_envoyer", call_id: "call-7" }, { tool: "bash", call_id: "call-9" }] }
    const interrupted = (interruption: unknown, over: Partial<Task> = {}) => {
      const task = host().find((x) => x.id === "t-mine")!
      Object.assign(task, { assignee: assigned, state: "failure", revision: 5, result: { error: "Le tour a été interrompu." },
        evidence: [conversation, `attempt:2:${(interruption as { outcome?: string } | undefined)?.outcome}`], interruption, ...over })
      return task
    }
    const card = () => document.querySelector<HTMLElement>('[data-section="task-interruption"]')

    it("tells an unknown outcome on the card with the operations in doubt, the conversation and the incident", async () => {
      interrupted(unknown)
      await open("taches/t-mine")
      await screen.findByRole("heading", { level: 1, name: "Payer la cantine" })
      const box = within(card()!)
      expect(box.getByText("Interrompue : résultat inconnu")).toBeTruthy()
      expect(box.getByText("commande_envoyer")).toBeTruthy()
      expect(box.getByText("bash")).toBeTruthy()
      expect(box.getByRole("link", { name: "Ouvrir la conversation" }).getAttribute("href")).toBe("#conversation/budget/01ARZ3NDEKTSV4RRFFQ69G5FAX")
      expect(box.getByRole("link", { name: "Voir l’incident" }).getAttribute("href")).toBe("#taches/persona-attempt%3At-mine%3A2")
      expect(card()!.textContent).toMatch(/Vérifiez à l’extérieur avant de relancer/)
    })

    it("warns before the relaunch confirmation of an unknown outcome, without changing the flow", async () => {
      const task = interrupted(unknown)
      await open("taches/t-mine")
      await screen.findByRole("heading", { level: 1, name: "Payer la cantine" })
      fireEvent.click(screen.getByRole("button", { name: "Relancer" }))
      await settle()
      const warning = launchBox().getByRole("note")
      expect(warning.textContent).toMatch(/peut-être déjà eu lieu à l’extérieur/)
      expect(warning.textContent).toMatch(/commande_envoyer/)
      expect(warning.textContent).toMatch(/Vérifiez avant de relancer/)
      expect(writes()).toEqual([])
      const order = launchBox().getByRole("note").compareDocumentPosition(confirm())
      expect(order & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
      fireEvent.click(confirm())
      await settle()
      expect(relaunchCalls()).toHaveLength(1)
      expect(task.state).toBe("running")
    })

    it("shows a clean stop as such, with no warning and no incident", async () => {
      interrupted({ attempt: 1, outcome: "stopped", uncertain_calls: [] })
      await open("taches/t-mine")
      await screen.findByRole("heading", { level: 1, name: "Payer la cantine" })
      const box = within(card()!)
      expect(box.getByText("Interrompue : arrêt propre")).toBeTruthy()
      expect(box.getByRole("link", { name: "Ouvrir la conversation" })).toBeTruthy()
      expect(box.queryByRole("link", { name: "Voir l’incident" })).toBeNull()
      expect(card()!.textContent).not.toMatch(/Vérifiez/)
      fireEvent.click(screen.getByRole("button", { name: "Relancer" }))
      await settle()
      expect(launchBox().queryByRole("note")).toBeNull()
      expect(confirm().disabled).toBe(false)
    })

    it("relaunches a task stopped after a send, instead of reopening it", async () => {
      const task = interrupted({ attempt: 1, outcome: "stopped", uncertain_calls: [] }, { state: "cancelled", may_have_sent: true })
      await open("taches/t-mine")
      await screen.findByRole("heading", { level: 1, name: "Payer la cantine" })
      expect(screen.queryByRole("button", { name: "Rouvrir" })).toBeNull()
      fireEvent.click(screen.getByRole("button", { name: "Relancer" }))
      await settle()
      expect(launchBox().getByRole("note").textContent).toMatch(/a peut-être déjà envoyé.*Vérifiez avant de relancer/)
      fireEvent.click(confirm())
      await settle()
      expect(relaunchCalls()).toHaveLength(1)
      expect(task.state).toBe("running")
    })

    it("warns before launching a task to do that may have sent", async () => {
      interrupted(undefined, { state: "todo", may_have_sent: true, evidence: [] })
      await open("taches/t-mine")
      fireEvent.click(await screen.findByRole("button", { name: "Lancer" }))
      await settle()
      expect(launchBox().getByRole("note").textContent).toMatch(/a peut-être déjà envoyé/)
    })

    it("leaves a failure that was not an interruption unchanged", async () => {
      interrupted(undefined, { evidence: [] })
      await open("taches/t-mine")
      await screen.findByRole("heading", { level: 1, name: "Payer la cantine" })
      expect(card()).toBeNull()
      fireEvent.click(screen.getByRole("button", { name: "Relancer" }))
      await settle()
      expect(launchBox().queryByRole("note")).toBeNull()
    })
  })

  it("offers Relancer only for an eligible failed persona task and says why otherwise", async () => {
    const tasks = host()
    const eligible = t("relaunch-ok", { title: "À relancer", assignee: assigned, state: "failure", revision: 4, result: { error: "Échec réseau." },
      after: [{ id: "t-done", title: "Classer les relevés", state: "done" }] })
    const pending = t("relaunch-dep", { title: "Dépend d’une tâche", assignee: assigned, state: "failure", revision: 2, result: { error: "Échec." },
      after: [{ id: "t-failed", title: "Synchroniser les photos", state: "failure" }] })
    const away = t("relaunch-away", { title: "Persona absent", assignee: { kind: "persona", id: "away" }, state: "failure", revision: 2, result: { error: "Échec." } })
    const mine = t("relaunch-owner", { title: "Tâche à moi", state: "failure", revision: 2 })
    const incident = t("relaunch-incident", { title: "Incident", kind: "incident", assignee: assigned, state: "failure", revision: 2 })
    const done = t("relaunch-done", { title: "Terminée", assignee: assigned, state: "done", revision: 2 })
    tasks.push(eligible, pending, away, mine, incident, done)
    await open("taches/relaunch-ok")
    expect(await screen.findByRole("heading", { level: 1, name: "À relancer" })).toBeTruthy()
    expect(screen.getByText("Échouée")).toBeTruthy()
    expect(screen.getByRole("button", { name: "Relancer" })).toBeTruthy()
    expect(screen.queryByRole("button", { name: "Rouvrir" })).toBeNull()
    for (const [id, title, reason] of [["relaunch-dep", "Dépend d’une tâche", /tâche précédente/],
      ["relaunch-away", "Persona absent", /n’est pas servi/]] as const) {
      await go(`taches/${id}`)
      expect(await screen.findByRole("heading", { level: 1, name: title })).toBeTruthy()
      expect(screen.queryByRole("button", { name: "Relancer" })).toBeNull()
      expect(screen.queryByRole("button", { name: "Rouvrir" })).toBeNull()
      expect(document.querySelector('[data-section="relaunch-refusal"]')?.textContent).toMatch(reason)
    }
    await go("taches/relaunch-owner")
    expect(await screen.findByRole("heading", { level: 1, name: "Tâche à moi" })).toBeTruthy()
    expect(screen.queryByRole("button", { name: "Relancer" })).toBeNull()
    expect(screen.getByRole("button", { name: "Rouvrir" })).toBeTruthy()
    expect(document.querySelector('[data-section="relaunch-refusal"]')).toBeNull()
    await go("taches/relaunch-incident")
    expect(await screen.findByRole("heading", { level: 1, name: "Incident" })).toBeTruthy()
    expect(screen.queryByRole("button", { name: "Relancer" })).toBeNull()
    expect(screen.queryByRole("button", { name: "Rouvrir" })).toBeNull()
    expect(screen.getByText(/ne se modifie pas d’ici/)).toBeTruthy()
    await go("taches/relaunch-done")
    expect(await screen.findByRole("heading", { level: 1, name: "Terminée" })).toBeTruthy()
    expect(screen.queryByRole("button", { name: "Relancer" })).toBeNull()
    expect(screen.getByRole("button", { name: "Rouvrir" })).toBeTruthy()
  })

  it.each([
    [412, "task_changed", /La tâche a changé/, true],
    [503, "conversations_unavailable", /Les conversations sont indisponibles/, false],
    [409, "persona_unavailable", /persona n’est pas disponible/, false],
    [409, "transition_refused", /persona est en pause/, true],
    [202, null, /Résultat inconnu/, true],
  ] as const)("does not retry a %s launch response (%s)", async (status, code, text, verify) => {
    const task = host((c) => c.path.endsWith("/start") ? { status, body: code ? { code } : {} } : undefined).find((x) => x.id === "t-mine")!
    task.assignee = assigned
    await open("taches/t-mine")
    fireEvent.click(await detailStart())
    fireEvent.click(confirm())
    expect((await launchBox().findByRole("alert")).textContent).toMatch(text)
    expect(confirm().disabled).toBe(true)
    fireEvent.click(launchBox().getByRole("button", { name: "Fermer" }))
    if (verify) {
      expect((await detailStart() as HTMLButtonElement).disabled).toBe(true)
      fireEvent.click(screen.getByRole("button", { name: "Relire la tâche" }))
      await waitFor(async () => expect((await detailStart() as HTMLButtonElement).disabled).toBe(false))
    }
    expect(startCalls()).toHaveLength(1)
  })

  it.each([
    [412, "task_changed", /La tâche a changé/, true],
    [503, "conversations_unavailable", /Les conversations sont indisponibles/, false],
    [409, "persona_unavailable", /persona n’est pas disponible/, false],
    [409, "transition_refused", /plus éligible|en pause/, true],
    [202, null, /Résultat inconnu/, true],
    [null, null, /Résultat inconnu/, true],
  ] as const)("does not retry a %s relaunch response (%s)", async (status, code, text, verify) => {
    const task = host((c) => {
      if (!c.path.endsWith("/relaunch")) return undefined
      if (status === null) throw new TypeError("network unavailable")
      return { status, body: code ? { code } : {} }
    }).find((x) => x.id === "t-mine")!
    Object.assign(task, { assignee: assigned, state: "failure", revision: 5, result: { error: "Modèle inaccessible." } })
    await open("taches/t-mine")
    fireEvent.click(await screen.findByRole("button", { name: "Relancer" }))
    await settle()
    const button = confirm()
    expect(button.disabled).toBe(false)
    fireEvent.click(button)
    expect((await launchBox().findByRole("alert")).textContent).toMatch(text)
    expect(confirm().disabled).toBe(true)
    fireEvent.click(launchBox().getByRole("button", { name: "Fermer" }))
    const relaunch = async () => (await screen.findByRole("button", { name: "Relancer" })) as HTMLButtonElement
    if (verify) {
      expect((await relaunch()).disabled).toBe(true)
      fireEvent.click(screen.getByRole("button", { name: "Relire la tâche" }))
      await waitFor(async () => expect((await relaunch()).disabled).toBe(false))
    }
    expect(relaunchCalls()).toHaveLength(1)
    expect(startCalls()).toHaveLength(0)
    expect(writes()).toHaveLength(1)
  })
})

describe("Travail, task stop", () => {
  const path = "/api/v1/tasks/t-running"
  const stopCalls = () => calls.filter((c) => c.path.endsWith("/stop"))
  const stopButton = () => screen.queryByRole("button", { name: "Arrêter" })
  const confirmation = () => {
    fireEvent.click(stopButton()!)
    return within(screen.getByRole("dialog", { name: "Arrêter la tâche ?" }))
  }

  it("requires a running task and literal true in detail, not a board snapshot or task ownership", async () => {
    const tasks = host((c, tasks) => c.path.startsWith("/api/v1/tasks?")
      ? { status: 200, body: { items: tasks.map((item) => ({ ...item, stoppable: true })), watermark: 0 } } : undefined)
    const task = tasks.find((t) => t.id === "t-running")!
    await open("taches")
    expect(stopButton()).toBeNull()
    expect(calls.filter((c) => c.path === path)).toHaveLength(0)
    expect(within(card(task.id)).getByRole("link", { name: task.title }).getAttribute("href")).toBe("#taches/t-running")
    await go("taches/t-running")
    expect(stopButton()).toBeNull()
    task.stoppable = "true"
    fireEvent.click(screen.getByRole("button", { name: "Relire la tâche" }))
    await settle()
    expect(stopButton()).toBeNull()
    task.stoppable = true
    await waitFor(() => expect(stopButton()).not.toBeNull(), { timeout: 2600 })
    const box = confirmation()
    expect(box.getByText("L’arrêt n’annulera pas les actions déjà effectuées.")).toBeTruthy()
    expect(document.activeElement).toBe(box.getByRole("button", { name: "Continuer la tâche" }))
    fireEvent.click(box.getByRole("button", { name: "Continuer la tâche" }))
    expect(document.activeElement).toBe(stopButton())
    const staleBox = confirmation()
    delete task.stoppable
    await waitFor(() => expect((staleBox.getByRole("button", { name: "Arrêter la tâche" }) as HTMLButtonElement).disabled).toBe(true), { timeout: 5000 })
    fireEvent.click(staleBox.getByRole("button", { name: "Fermer" }))
    expect(stopButton()).toBeNull()
    tasks.find((t) => t.id === "t-done")!.stoppable = true
    await go("taches/t-done")
    expect(stopButton()).toBeNull()
    expect(stopCalls()).toEqual([])
  }, 9000)

  it.each(["cancelled", "done"] as const)("uses the start capability, requests once, and follows the %s outcome", async (outcome) => {
    const task = host((c, tasks) => {
      const item = tasks.find((t) => t.id === "t-running")!
      if (c.path === `${path}/start`) {
        Object.assign(item, { state: "running", revision: 8, stoppable: true })
        return { status: 202, body: detailOf(item), etag: '"8"' }
      }
      if (c.path === `${path}/stop`) return { status: 202, body: detailOf(item), etag: '"8"' }
    }).find((t) => t.id === "t-running")!
    const evidence = "conversation:shopper/01ARZ3NDEKTSV4RRFFQ69G5FAW"
    Object.assign(task, { state: "todo", revision: 7, result: { answer: "Réponse originale." }, evidence: [evidence] })
    await open("taches/t-running")
    fireEvent.click(await screen.findByRole("button", { name: "Lancer" }))
    fireEvent.click(within(screen.getByRole("dialog", { name: /Lancer avec/ })).getByRole("button", { name: "Lancer" }))
    await screen.findByRole("button", { name: "Arrêter" })
    const confirm = confirmation().getByRole("button", { name: "Arrêter la tâche" })
    act(() => { fireEvent.click(confirm); fireEvent.click(confirm) })
    expect(await screen.findByText(/^Arrêt demandé/)).toBeTruthy()
    expect(screen.queryByText("Annulée", { exact: true })).toBeNull()
    expect(stopButton()).toBeNull()
    expect(stopCalls()).toEqual([{ method: "POST", path: `${path}/stop`, body: null,
      headers: { "if-match": '"8"', "x-bosco-request": "1" } }])
    fireEvent.click(screen.getByRole("button", { name: "Relire la tâche" }))
    await settle()
    expect(stopButton()).toBeNull()
    delete task.stoppable
    Object.assign(task, { state: outcome, revision: 9, ...(outcome === "done" ? { result: { answer: "Dernière réponse." } } : { block_reason: "The owner requested a stop." }) })
    expect(await screen.findByText(outcome === "done" ? "Dernière réponse." : "Annulée", {}, { timeout: 2600 })).toBeTruthy()
    if (outcome === "cancelled") {
      expect(screen.getByText("Réponse originale.")).toBeTruthy()
      expect(screen.getByText("Arrêtée à votre demande.")).toBeTruthy()
      expect(screen.queryByText("Bloquée parce que")).toBeNull()
    }
    expect(screen.getByRole("link", { name: "Conversation de Shopper" }).getAttribute("href")).toBe(`#${evidence.replace(":", "/")}`)
    expect(screen.queryByRole("region", { name: "Échec" })).toBeNull()
    expect(screen.queryByText(/^Arrêt demandé/)).toBeNull()
    expect(stopCalls()).toHaveLength(1)
  })

  it("does not replace a completion read while the stop response is in flight", async () => {
    let acknowledge!: (reply: Reply) => void
    const response = new Promise<Reply>((resolve) => { acknowledge = resolve })
    const task = host((c) => c.path === `${path}/stop` ? response : undefined).find((t) => t.id === "t-running")!
    Object.assign(task, { revision: 8, stoppable: true })
    await open("taches/t-running")
    fireEvent.click(confirmation().getByRole("button", { name: "Arrêter la tâche" }))
    const receipt = detailOf(task)
    Object.assign(task, { state: "done", revision: 9, result: { answer: "Terminée avant la réponse HTTP." } })
    expect(await screen.findByText("Terminée avant la réponse HTTP.", {}, { timeout: 2600 })).toBeTruthy()
    await act(async () => acknowledge({ status: 202, body: receipt, etag: '"8"' }))
    expect(screen.getByText("Terminée avant la réponse HTTP.")).toBeTruthy()
    expect(screen.queryByText(/^Arrêt demandé/)).toBeNull()
    expect(stopCalls()).toHaveLength(1)
  })

  it.each([[409, /ne peut plus être arrêtée/], [412, /a changé/], [null, /Résultat inconnu/], [200, /Résultat inconnu/]] as const)(
    "rereads after stop response %s without resending", async (status, message) => {
      let offline = false
      const task = host((c) => {
        if (c.path === `${path}/stop`) {
          if (status === null) { offline = true; throw new TypeError("network unavailable") }
          return { status }
        }
        if (c.path === path && offline) throw new TypeError("network unavailable")
      }).find((t) => t.id === "t-running")!
      Object.assign(task, { revision: 8, stoppable: true })
      await open("taches/t-running")
      fireEvent.click(confirmation().getByRole("button", { name: "Arrêter la tâche" }))
      expect(await screen.findByText(message)).toBeTruthy()
      expect(stopButton()).toBeNull()
      if (offline) {
        fireEvent.click(screen.getByRole("button", { name: "Relire la tâche" }))
        expect(await screen.findByText(/Impossible de relire la tâche/)).toBeTruthy()
        expect(stopButton()).toBeNull()
        offline = false
      }
      delete task.stoppable
      Object.assign(task, { state: "cancelled", revision: 9, result: { error: "The owner requested a stop." } })
      fireEvent.click(screen.getByRole("button", { name: "Relire la tâche" }))
      expect(await screen.findByRole("region", { name: "Motif de l’annulation" })).toBeTruthy()
      expect(screen.queryByRole("region", { name: "Échec" })).toBeNull()
      expect(stopCalls()).toHaveLength(1)
    })
})

describe("Travail, refus du serveur", () => {
  it("shows the server's refusal and moves nothing", async () => {
    host((c) => (c.method === "PATCH" && c.path === "/api/v1/tasks/t-blocked" ? { status: 409, body: { code: "transition_refused", errors: [{ code: "transition_refused", path: "", message: "a task cannot go from blocked to done" }] } } : undefined))
    await open("taches")
    openMoves("t-blocked")
    fireEvent.click(within(card("t-blocked")).getByRole("button", { name: "Fait : terminer" }))
    await settle()
    expect(screen.getByRole("alert").textContent).toBe("Refusé : a task cannot go from blocked to done. Rien n’a été déplacé.")
    expect(columnCards("todo")).toContain("t-blocked")
    expect(writes()).toHaveLength(1)
  })
})

describe("Aujourd’hui", () => {
  it("counts only what needs the owner, and shows what is stuck, waiting, with the team and done apart", async () => {
    host()
    await open("aujourdhui")
    expect(await screen.findByRole("heading", { level: 1, name: "1 chose vous attend." })).toBeTruthy()
    const nav = screen.getByRole("navigation", { name: "Vues" })
    expect(within(nav).getByRole("link", { name: /Aujourd’hui/ }).textContent).toBe("Aujourd’hui1, 1 pour vous")
    expect(within(nav).getByRole("link", { name: /Travail/ }).textContent).toBe("Travail")
    const section = (name: string) => screen.getByRole("heading", { name }).closest("section")!
    expect(within(section("Pour vous")).getByRole("link", { name: "Payer la cantine" }).getAttribute("href")).toBe("#taches/t-mine")
    expect([...section("À débloquer").querySelectorAll("[data-task-id]")].map((a) => a.getAttribute("data-task-id"))).toEqual(["t-blocked", "t-failed"])
    expect([...section("En attente").querySelectorAll("[data-task-id]")].map((a) => a.getAttribute("data-task-id"))).toEqual(["t-waiting"])
    expect([...section("L’équipe s’en occupe").querySelectorAll("[data-task-id]")].map((a) => a.getAttribute("data-task-id"))).toEqual(["t-team", "t-running", "t-ext"])
    expect([...section("Tâches terminées").querySelectorAll("[data-task-id]")].map((a) => a.getAttribute("data-task-id"))).toEqual(["t-done"])
    fireEvent.click(screen.getByRole("button", { name: "Tout le travail terminé" }))
    await settle()
    expect(location.hash).toBe("#taches")
    expect(screen.getByRole("tab", { name: "Terminées · 2" }).getAttribute("aria-selected")).toBe("true")
  })

  it("finishes the owner's task in place at its revision", async () => {
    host()
    await open("aujourdhui")
    fireEvent.click(await screen.findByRole("button", { name: "Terminer « Payer la cantine »" }))
    await settle()
    expect(writes().map((c) => [c.method, c.path, c.headers["if-match"]])).toEqual([["POST", "/api/v1/tasks/t-mine/done", '"3"']])
    expect(await screen.findByRole("heading", { level: 1, name: "Rien ne vous attend." })).toBeTruthy()
  })
})

describe("Task dependencies", () => {
  const assigned = { kind: "persona", id: "budget" }

  it("shows what a task waits for on the board and in detail, names a failed one, and withholds launch", async () => {
    const tasks = host()
    tasks.push(t("t-dep", {
      title: "Publier les comptes", assignee: assigned, auto_hold: "waiting_dependency",
      after: [
        { id: "t-failed", title: "Synchroniser les photos", state: "failure" },
        { id: "t-mine", title: "Payer la cantine", state: "todo" },
      ],
    }))
    await open("taches")
    expect(within(card("t-dep")).queryByRole("button", { name: /^Lancer/ })).toBeNull()
    expect(card("t-dep").querySelector('[data-section="task-after"]')?.textContent)
      .toBe("Attend : Synchroniser les photos (échouée), Payer la cantine")
    await go("taches/t-dep")
    await screen.findByRole("heading", { level: 1, name: "Publier les comptes" })
    expect(document.querySelector('[data-section="task-after"]')?.textContent)
      .toBe("Attend : Synchroniser les photos (échouée), Payer la cantine")
    expect(document.querySelector('[data-section="auto-hold"]')?.textContent)
      .toBe("Lancement automatique : attend qu’une tâche précédente soit terminée")
    expect(screen.queryByRole("button", { name: "Lancer" })).toBeNull()
  })

  it("adds a predecessor when creating a task and removes it on edit", async () => {
    const tasks = host()
    tasks.push(t("t-a", { title: "Première" }))
    await open("taches")
    fireEvent.click(await screen.findByRole("button", { name: "Ajouter une tâche" }))
    const box = await dialog()
    fireEvent.change(within(box).getByLabelText("Titre"), { target: { value: "Seconde" } })
    fireEvent.change(within(box).getByLabelText("Catégorie"), { target: { value: "maison" } })
    fireEvent.change(within(box).getByLabelText("Ajouter une tâche précédente"), { target: { value: "t-a" } })
    expect(within(box).getByText("Première")).toBeTruthy()
    fireEvent.click(within(box).getByRole("button", { name: "Ajouter", hidden: true }))
    await settle()
    expect(JSON.parse(writes()[0].body!)).toEqual({ title: "Seconde", category: "maison", assignee: "owner", after: ["t-a"] })

    await go("taches/t-mine")
    fireEvent.click(await screen.findByRole("button", { name: "Modifier" }))
    const form = () => screen.getByRole("form", { name: "Modifier la tâche" })
    fireEvent.change(within(form()).getByLabelText("Ajouter une tâche précédente"), { target: { value: "t-a" } })
    fireEvent.click(within(form()).getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(JSON.parse(writes()[1].body!)).toEqual({ after: ["t-a"] })
    expect(screen.getByText("Attend : Première")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Modifier" }))
    fireEvent.click(within(form()).getByRole("button", { name: "Retirer Première" }))
    fireEvent.click(within(form()).getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(JSON.parse(writes()[2].body!)).toEqual({ after: [] })
    expect(screen.queryByText("Attend : Première")).toBeNull()
  })
})

describe("finishing a task from Aujourd’hui", () => {
  it.each([
    [412, "task_changed", "a changé depuis la dernière lecture"],
    [409, "transition_refused", "ne peut plus être terminée d’ici"],
    [404, "not_found", "n’a pas pu être terminée : not_found."],
  ])("says a refusal %i %s as one", async (status, code, said) => {
    host((c) => (c.path.endsWith("/done") ? { status, body: { code, errors: [] } } : undefined))
    await open("aujourdhui")
    fireEvent.click(await screen.findByRole("button", { name: "Terminer « Payer la cantine »" }))
    await settle()
    expect(document.body.textContent).toContain(said)
  })
})

it.each([["a cut connection", "cut"], ["a gateway error", "502"]])("on Aujourd’hui, after %s, says a task may already be finished", async (_, how) => {
  host((c) => {
    if (!c.path.endsWith("/done")) return undefined
    if (how === "cut") throw new TypeError("network")
    return { status: 502 }
  })
  await open("aujourdhui")
  fireEvent.click(await screen.findByRole("button", { name: "Terminer « Payer la cantine »" }))
  await settle()
  expect(document.body.textContent).toContain("c’est peut-être déjà fait")
  expect(document.body.textContent).not.toContain("n’a pas pu")
})
