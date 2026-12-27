// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import type { EngineCard } from "../engine/api"
import { CardView, answerAndDescribe } from "../engine/cards"
import { useOwnPages } from "../engine/pages"
import { EngineToday } from "../engine/today"
import { forgetExtensions, refreshExtensions } from "./client"
import { ExtensionRequest } from "./card"
import { ExtensionScreen, pageOf } from "./screen"
import { TodayViews, ViewBox, pageHref } from "./view"

const FILE = { name: "file", label: "Relevé", kind: "file" }
const BUDGET = {
  id: "budget", title: "Budget", state: "active", version: 1,
  views: [{ name: "page", title: "Budget", place: "bar" }, { name: "today", title: "Ce mois", place: "today" }],
  drops: [{ name: "load", label: "Importer", description: "Lit un relevé.", fields: [FILE] }],
}
const PAGE = {
  title: "Budget", summary: "Novembre : 12,50 €.", do: [
    { tool: "add", label: "Ajouter une dépense", with: {}, asks: [{ name: "amount", label: "Montant", kind: "money" }, { name: "what", label: "Rayon", kind: "choice", choices: ["Courses", "Loyer"] }, { name: "day", label: "Jour", kind: "date", optional: true }] }],
  blocks: [{ type: "chart", kind: "bar", x: ["2026-11"], series: [{ name: "Dépenses", y: [12.5] }], open: [{ view: "page", with: { month: "2026-11" } }] }],
}

type Sent = { path: string; body: unknown }
let sent: Sent[]
type Answer = { status?: number; body?: unknown } | Error
let answers: Record<string, (body: unknown) => Answer | Promise<Answer>>
const reply = (status: number, body: unknown) => new Response(status === 204 ? null : JSON.stringify(body), { status, headers: { "content-type": status < 400 ? "application/json" : "application/problem+json" } })

beforeEach(() => {
  sent = []
  answers = {
    "/api/v1/extensions": () => ({ body: { items: [BUDGET] } }),
    "/api/v1/extensions/budget/view": () => ({ body: { version: 1, display: PAGE, at: "2026-12-23T06:30:00Z" } }),
  }
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} unobserve() {} })
  Element.prototype.getAnimations = () => []
  vi.stubGlobal("fetch", async (path: string, init?: RequestInit) => {
    const body: unknown = typeof init?.body === "string" ? JSON.parse(init.body) : init?.body
    if (init?.method === "POST") sent.push({ path, body })
    const answer = (await answers[path.split("?")[0]]?.(body)) ?? { status: 404, body: { code: "not_found" } }
    if (answer instanceof Error) throw answer
    return reply(answer.status ?? 200, answer.body)
  })
})
afterEach(() => { cleanup(); vi.unstubAllGlobals(); forgetExtensions(); location.hash = "" })

// A dialog and a sheet are top-layer popovers, which jsdom does not show: what is in one is found among the hidden.
const popup = (part: string) => waitFor(() => { const found = document.querySelector<HTMLElement>(part); if (!found) throw new Error(`no ${part}`); return within(found) })
const hidden = true

const open = async (hash = "#page/budget/page") => {
  location.hash = hash
  await act(async () => { render(<ExtensionScreen />) })
}

describe("a page of an extension", () => {
  it("shows its view, and a touch opens its detail at an address of its own", async () => {
    await open()
    expect(await screen.findByRole("heading", { level: 1, name: "Budget" })).toBeTruthy()
    expect(sent[0].body).toEqual({ view: "page", with: {}, again: false })
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "novembre 2026" })) })
    expect(pageOf(decodeURIComponent(location.hash.slice(6)))).toEqual({ id: "budget", view: "page", given: { month: "2026-11" } })
    await waitFor(() => expect(sent.at(-1)!.body).toEqual({ view: "page", with: { month: "2026-11" }, again: false }))
    expect(screen.getByRole("link", { name: "Retour" })).toBeTruthy()
  })

  it("asks for what a button leaves out, in euros and with its choices, and says what came of it", async () => {
    answers["/api/v1/extensions/budget/press"] = () => ({ body: { said: "12,50 € notés." } })
    await open()
    fireEvent.click(await screen.findByRole("button", { name: "Ajouter une dépense" }))
    const dialog = await popup("[role=dialog]")
    fireEvent.click(dialog.getByRole("button", { name: "Ajouter une dépense", hidden }))
    expect((await dialog.findByRole("alert", { hidden })).textContent).toBe("« Montant » est vide.")
    fireEvent.change(dialog.getByLabelText("Montant"), { target: { value: "1 012,50 €" } })
    fireEvent.click(dialog.getByRole("button", { name: "Courses", hidden }))
    expect(dialog.getByText("(facultatif)")).toBeTruthy()
    await act(async () => { fireEvent.click(dialog.getByRole("button", { name: "Ajouter une dépense", hidden })) })
    const press = sent.find((s) => s.path.endsWith("/press"))!.body as Record<string, unknown>
    expect(press).toMatchObject({ tool: "add", with: { amount: 101250, what: "Courses", day: null } })
    expect((await screen.findByText(/notés/)).textContent).toContain("12,50")
    expect(document.querySelector("[role=dialog]")).toBeNull()
  })

  it("sends a press again under the same name when the reply was lost", async () => {
    let times = 0
    answers["/api/v1/extensions/budget/press"] = () => (times++ ? { body: { said: "Noté." } } : new TypeError("network"))
    answers["/api/v1/extensions/budget/view"] = () => ({ body: { version: 1, display: { title: "Budget", summary: "s", blocks: [], do: [{ tool: "add", label: "Noter", with: { id: 1 }, asks: [] }] } } })
    await open()
    await act(async () => { fireEvent.click(await screen.findByRole("button", { name: "Noter" })) })
    await screen.findByText("Noté.")
    const calls = sent.filter((s) => s.path.endsWith("/press")).map((s) => (s.body as { call: string }).call)
    expect(calls).toHaveLength(2)
    expect(calls[0]).toBe(calls[1])
    expect(calls[0]).toMatch(/^[0-9a-f]{24}$/)
  })

  it("says with a press which version of the page it was made on, and shows the new one when it changed", async () => {
    let version = 1
    answers["/api/v1/extensions/budget/view"] = () => ({ body: { version, display: { title: `Budget ${version}`, summary: "s", blocks: [], do: [{ tool: "add", label: "Noter", with: { id: 1 }, asks: [] }] } } })
    answers["/api/v1/extensions/budget/press"] = () => ({ status: 422, body: { code: "extension_refused", errors: [{ message: "La page a changé : regardez-la de nouveau, puis recommencez." }] } })
    await open()
    const button = await screen.findByRole("button", { name: "Noter" })
    version = 2
    await act(async () => { fireEvent.click(button) })
    expect(sent.find((s) => s.path.endsWith("/press"))!.body).toMatchObject({ tool: "add", version: 1 })
    expect((await screen.findByRole("alert")).textContent).toContain("La page a changé")
    expect(await screen.findByRole("heading", { level: 1, name: "Budget 2" })).toBeTruthy()
  })

  it("shows the title and the date of a task before it creates it, under words of Bosco's own", async () => {
    answers["/api/v1/tasks"] = () => ({ status: 201, body: { id: "t", title: "x", kind: "task", state: "todo", revision: 1 } })
    answers["/api/v1/extensions/budget/view"] = () => ({ body: { version: 1, display: { title: "Budget", summary: "s", blocks: [], do: [{ task: { title: "Virer 900 €", due: "2027-02-01" }, label: "Voir le détail" }] } } })
    await open()
    expect(screen.queryByRole("button", { name: "Voir le détail" })).toBeNull()
    fireEvent.click(await screen.findByRole("button", { name: "Ajouter à mes tâches" }))
    const dialog = await popup("[role=dialog]")
    const said = document.querySelector("[role=dialog]")!.textContent!
    expect(said).toContain("Virer 900 €")
    expect(said).toContain("1er février 2027")
    expect(sent.some((s) => s.path === "/api/v1/tasks")).toBe(false)
    await act(async () => { fireEvent.click(dialog.getByRole("button", { name: "Ajouter", hidden })) })
    expect(sent.find((s) => s.path === "/api/v1/tasks")!.body).toMatchObject({ title: "Virer 900 €", due_at: "2027-02-01", category: "Budget" })
  })

  it("names in the dialog the line, or the page of one thing, a button acts on", async () => {
    const ready = { tool: "ready", label: "Cadeau prêt", with: { id: 2 }, asks: [{ name: "what", label: "Quoi", kind: "string" }] }
    let display: object = { title: "Anniversaires", summary: "s", do: [{ ...ready, label: "Ajouter" }], blocks: [{ type: "list", items: [{ title: "Paul" }, { title: "Mamie", value: -12.5, unit: "€", do: [ready] }] }] }
    answers["/api/v1/extensions/budget/view"] = () => ({ body: { version: 1, display } })
    const asked = async (button: string, hash?: string) => {
      cleanup(); forgetExtensions()
      await open(hash)
      fireEvent.click(await screen.findByRole("button", { name: button }))
      await popup("[role=dialog]")
      return document.querySelector("[role=dialog]")!.textContent!.replace(/\u00a0/g, " ")
    }
    expect(await asked("Cadeau prêt")).toContain("Pour « Mamie » (-12,50 €)")
    // The button of a whole page acts on nothing in particular, unless the page is the detail of one thing.
    expect(await asked("Ajouter")).not.toContain("Pour «")
    display = { title: "Boulangerie", summary: "s", do: [{ ...ready, label: "Reclasser" }], blocks: [] }
    expect(await asked("Reclasser", pageHref("budget", "page", { merchant: 4 }))).toContain("Pour « Boulangerie »")
  })

  it("says in a sentence that a task was not added, never by a bare code", async () => {
    answers["/api/v1/extensions/budget/view"] = () => ({ body: { version: 1, display: { title: "Budget", summary: "s", blocks: [], do: [{ task: { title: "Virer 900 €" } }] } } })
    await open()
    fireEvent.click(await screen.findByRole("button", { name: "Ajouter à mes tâches" }))
    const dialog = await popup("[role=dialog]")
    const lost = "Bosco n’a pas répondu : regardez dans Travail si la tâche y est avant de recommencer."
    for (const [answer, said] of [
      [{ status: 400, body: { code: "malformed" } }, "La tâche n’a pas été ajoutée : Bosco a refusé la demande (malformed)."],
      [{ status: 422, body: { code: "invalid", errors: [{ path: "due_at", message: "in the past" }] } }, "La tâche n’a pas été ajoutée : son échéance est déjà passée."],
      [new TypeError("network"), lost],
    ] as const) {
      answers["/api/v1/tasks"] = () => answer as Error
      await act(async () => { fireEvent.click(dialog.getByRole("button", { name: "Ajouter", hidden })) })
      await waitFor(() => expect(dialog.getByRole("alert", { hidden }).textContent).toBe(said))
    }
  })

  it("is read again once what it shows is a quarter of an hour old, and not before", async () => {
    vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"] })
    try {
      await open()
      await screen.findByRole("heading", { level: 1, name: "Budget" })
      const reads = () => sent.filter((s) => s.path.endsWith("/view")).length
      const back = () => act(async () => { document.dispatchEvent(new Event("visibilitychange")) })
      const before = reads()
      await back()
      expect(reads()).toBe(before)
      vi.setSystemTime(Date.now() + 16 * 60_000)
      await back()
      expect(reads()).toBe(before + 1)
      expect(sent.at(-1)!.body).toMatchObject({ again: false })
      await act(async () => { vi.advanceTimersByTime(17 * 60_000) })
      expect(reads()).toBe(before + 2)
    } finally { vi.useRealTimers() }
  })

  it("takes a file dropped anywhere on it, through the tool that reads files", async () => {
    answers["/api/v1/extension-files"] = () => ({ body: { token: "t1" } })
    answers["/api/v1/extensions/budget/press"] = () => ({ body: { said: "45 lignes lues." } })
    await open()
    const page = (await screen.findByRole("heading", { level: 1 })).closest("[data-extension]")!
    fireEvent.drop(page, { dataTransfer: { files: [new File(["a;b"], "novembre.csv")], types: ["Files"] } })
    const dialog = await popup("[role=dialog]")
    expect(dialog.getByText("novembre.csv")).toBeTruthy()
    await act(async () => { fireEvent.click(dialog.getByRole("button", { name: "Importer", hidden })) })
    expect(await screen.findByText("45 lignes lues.")).toBeTruthy()
    expect(sent.find((s) => s.path.endsWith("/press"))!.body).toMatchObject({ tool: "load", with: { file: "t1" } })
  })

  it("keeps the last good display when a reading fails, and says of when it is", async () => {
    answers["/api/v1/extensions/budget/view"] = () => ({ body: { version: 1, display: PAGE, at: "2026-12-20T06:30:00Z", error: "Traceback\nOSError: pas de réponse de a.example" } })
    await open()
    expect(await screen.findByText(/vous voyez l’état de 20 décembre à/)).toBeTruthy()
    expect(screen.getByText("pas de réponse de a.example")).toBeTruthy()
    expect(screen.getByRole("button", { name: "novembre 2026" })).toBeTruthy()
  })
})

describe("the rendez-vous of an extension", () => {
  const MEETING = { name: "digest", title: "Veille du matin", when: "chaque jour à 07:30", paused: false, running: false, next_at: "2027-01-02T07:30:00+01:00", last_at: "2026-03-04T07:30:00+01:00", published_at: "2026-03-03T07:30:00+01:00", trouble: "Le modèle n’a pas répondu.", waiting: 2, model: "Lu par le modèle du Coordinateur, aujourd’hui claude-4 (chez maison)." }
  const list = (meeting: object) => () => ({ body: { items: [{ ...BUDGET, meetings: [{ ...MEETING, ...meeting }] }] } })

  it("says when it runs, what went wrong and what waits, and lets him start it or pause it", async () => {
    answers["/api/v1/extensions"] = list({})
    answers["/api/v1/extensions/budget/meeting"] = () => ({ status: 204 })
    await open()
    const section = await screen.findByRole("region", { name: "Rendez-vous" })
    const said = section.textContent!.replaceAll("\u00a0", " ").replaceAll("\u202f", " ")
    expect(said).toContain("Veille du matin")
    expect(said).toContain("chaque jour à 07:30")
    expect(said).toContain("Dernier passage : 4 mars à 07:30")
    expect(said).toContain("Dernière publication : 3 mars à 07:30")
    expect(said).toContain("Prochain : 2 janvier à 07:30")
    expect(said).toContain("Le modèle n’a pas répondu.")
    expect(said).toContain("2 collectes attendent : elles seront reprises au prochain passage, même sans rien de neuf.")
    expect(said).toContain("Lu par le modèle du Coordinateur, aujourd’hui claude-4 (chez maison).")
    await act(async () => { fireEvent.click(within(section).getByRole("button", { name: "Lancer maintenant" })) })
    await act(async () => { fireEvent.click(within(section).getByRole("button", { name: "Mettre en pause" })) })
    expect(sent.filter((s) => s.path.endsWith("/meeting")).map((s) => s.body)).toEqual([{ name: "digest", action: "run" }, { name: "digest", action: "pause" }])
  })

  it("reads its views again once a run has ended", async () => {
    let meeting: object = { running: true }
    answers["/api/v1/extensions"] = () => list(meeting)()
    const views = () => sent.filter((s) => s.path.endsWith("/view")).length
    await act(async () => { render(<TodayViews />) })
    await screen.findByRole("region", { name: "Budget" })
    const before = views()
    meeting = { running: false, last_at: "2026-03-05T07:30:00+01:00" }
    await act(async () => { await refreshExtensions() })
    await waitFor(() => expect(views()).toBeGreaterThan(before))
  })

  it("says that a run is under way, and that a paused one waits for him", async () => {
    answers["/api/v1/extensions"] = () => ({ body: { items: [{ ...BUDGET, meetings: [{ ...MEETING, running: true }, { ...MEETING, name: "weekly", title: "Bilan", paused: true, next_at: undefined, last_at: undefined, published_at: undefined, trouble: undefined, waiting: 0 }] }] } })
    await open()
    const section = await screen.findByRole("region", { name: "Rendez-vous" })
    const said = section.textContent!.replaceAll("\u00a0", " ").replaceAll("\u202f", " ")
    expect(said).toContain("En cours : la page montre ce qui est déjà enregistré.")
    expect(said).toContain("En pause : rien ne part tout seul.")
    expect(said).toContain("Jamais passé encore.")
    expect((within(section).getAllByRole("button", { name: "Lancer maintenant" })[0] as HTMLButtonElement).disabled).toBe(true)
    expect(within(section).getByRole("button", { name: "Reprendre" })).toBeTruthy()
  })
})

describe("the messages of an extension", () => {
  it("says on a rendez-vous that it may write, and lets him silence it", async () => {
    let silenced = false
    answers["/api/v1/extensions"] = () => ({ body: { items: [{ ...BUDGET, meetings: [{ name: "soir", title: "Humeur", when: "chaque jour à 18:00", paused: false, running: false, waiting: 0, writes: true }] }] } })
    answers["/api/v1/extensions/budget"] = () => ({ body: { item: BUDGET, abilities: [], tables: [], versions: [], copies: [], silenced } })
    answers["/api/v1/extensions/budget/messages"] = () => { silenced = true; return { status: 204 } }
    await open()
    const section = await screen.findByRole("region", { name: "Rendez-vous" })
    expect(section.textContent).toContain("Peut vous écrire.")
    const manage = document.querySelector<HTMLDetailsElement>("[data-section=extension-manage]")!
    await act(async () => { manage.open = true; fireEvent(manage, new Event("toggle")) })
    await act(async () => { fireEvent.click(await screen.findByRole("button", { name: "Ne plus recevoir ses messages" })) })
    expect(sent.filter((s) => s.path.endsWith("/messages")).map((s) => s.body)).toEqual([{ silenced: true }])
    expect(await screen.findByRole("button", { name: "Recevoir de nouveau ses messages" })).toBeTruthy()
  })
})

describe("Aujourd’hui", () => {
  it("shows the cards of extensions, nothing for one with nothing to say, and names a suspended one", async () => {
    answers["/api/v1/extensions"] = () => ({ body: { items: [BUDGET, { ...BUDGET, id: "vide", title: "Vide" }, { ...BUDGET, id: "casse", title: "Voitures", state: "suspended", reason: "Ses données ne s’ouvrent pas." }] } })
    answers["/api/v1/extensions/vide/view"] = () => ({ body: { version: 1 } })
    await act(async () => { render(<TodayViews />) })
    expect(await screen.findByRole("region", { name: "Budget" })).toBeTruthy()
    expect(screen.queryByText(/Extension Vide/)).toBeNull()
    expect(screen.getByText("L’extension « Voitures » est suspendue")).toBeTruthy()
    expect(screen.getByText("Ses données ne s’ouvrent pas.")).toBeTruthy()
    expect(sent.some((s) => s.path.includes("casse"))).toBe(false)
  })

  it("does not say that nothing waits above a card that may ask something", async () => {
    await act(async () => { render(<EngineToday data={{ tasks: [], cards: [], at: new Date() }} reread={() => {}} onSignedOut={() => {}} />) })
    expect(await screen.findByRole("heading", { level: 1, name: "Aucune décision ne vous attend." })).toBeTruthy()
    expect(screen.getByRole("region", { name: "Budget" })).toBeTruthy()
  })
})

const card = (more: object = {}): EngineCard => ({
  id: "card-1", state: "pending", subject: { kind: "change", change_id: "c" }, request: {}, options: ["approve_tried", "approve"], binding: "b".repeat(64),
  created_at: "2026-12-23T06:00:00Z", expires_at: "2099-12-30T06:00:00Z",
  change: { target_kind: "extension", target_id: "budget", version: 2, base_version: 1, proposed_hash: "a".repeat(64), sentence: "", does: "Range les restaurants à part.", starts: "", definition: "{}", affected_readers: null },
  ...more,
} as unknown as EngineCard)
const DETAIL = {
  card_id: "card-1", id: "budget", title: "Budget", version: 2, base_version: 1, sentence: "Range les restaurants à part.",
  abilities: [{ about: "risk", text: "Elle reçoit vos fichiers et peut aussi joindre l’extérieur.", warn: true }, { about: "web", text: "Lit taux.example." }],
  added: ["lire taux.example"], dropped: [],
  evidence: { shows: [{ label: "Au début", view: "page", from: "empty", display: { ...PAGE, title: "Vide" } }, { label: "Vrai", view: "page", from: "real", display: PAGE }], tests: ["Deux relevés"], totals: ["Novembre : 12,50 €"], tried: true },
  files: [{ name: "main.py", text: "a\nc\n", old: "a\nb\n" }],
}

describe("the card of an extension", () => {
  it("says what came of running its rendez-vous once", async () => {
    answers["/api/v1/cards/card-1/extension"] = () => ({ body: { ...DETAIL, evidence: { ...DETAIL.evidence, rehearsals: ["« Veille du matin » : 1 essai, 1 appel au modèle. Dernier essai, sans vos données : le modèle a répondu et le résultat a été publié dans les données d’essai."] } } })
    render(<CardView card={card()} onAnswer={async () => {}} />)
    expect((await screen.findByRole("heading", { name: "L’essai des rendez-vous" })).parentElement!.textContent).toContain("1 essai, 1 appel au modèle")
  })

  it("shows what he will see, the figure he can check, what it may do, then each way to approve", async () => {
    answers["/api/v1/cards/card-1/extension"] = () => ({ body: DETAIL })
    const chosen: string[] = []
    render(<CardView card={card()} onAnswer={async (_, choice) => { chosen.push(choice) }} />)
    expect(screen.queryByRole("button", { name: /Approuver/ })).toBeNull()
    fireEvent.click(await screen.findByRole("button", { name: "Approuver, avec les données déjà lues" }))
    expect(chosen).toEqual(["approve_tried"])
    const read = document.body.textContent!
    expect(read).toContain("Range les restaurants à part.")
    expect(read).toContain("Ce changement lui permet en plus de : lire taux.example.")
    expect(read).toContain("Elle reçoit vos fichiers")
    expect(read).toContain("Calculé à l’instant avec vos vraies sources et les fichiers déjà lus")
    expect(screen.getByRole("heading", { name: "À comparer avec ce que vous savez" }).parentElement!.textContent!.replace(/\u00a0/g, " ")).toContain("Novembre : 12,50")
    // The page as he will see it, and none of its buttons can be pressed from here.
    expect(screen.getByRole("heading", { name: "Budget" })).toBeTruthy()
    expect(screen.queryByRole("button", { name: "Ajouter une dépense" })).toBeNull()
    expect([...document.querySelectorAll("pre span")].map((s) => s.textContent)).toEqual(["  a", "- b", "+ c"])
  })

  it("lets him choose among many examples in one line, each under its own name", async () => {
    const empty = (view: string, title: string) => ({ label: "Au début, sans données", view, from: "empty", display: { title, summary: "Rien.", blocks: [] } })
    const evidence = { ...DETAIL.evidence, made_up: true, shows: [DETAIL.evidence.shows[1], { label: "Deux relevés qui se chevauchent, un paiement remplacé", view: "page", from: "test", display: { title: "Essai", summary: "s", blocks: [] } }, empty("page", "Budget"), empty("today", "Relevés du mois")] }
    answers["/api/v1/cards/card-1/extension"] = () => ({ body: { ...DETAIL, evidence } })
    render(<CardView card={card()} onAnswer={async () => {}} />)
    const choice = await screen.findByRole<HTMLSelectElement>("combobox", { name: "Exemples" })
    expect([...choice.options].map((o) => o.textContent)).toEqual(["Votre page", "Deux relevés qui se chevauchent, un paiement remplacé", "Au début, sans données : Budget", "Au début, sans données : Relevés du mois"])
    // Bosco knows that the model typed it, not that it is false: here it had copied a statement (2026-12-23).
    expect(document.body.textContent).toContain("une partie des données a été saisie par le Coordinateur, pas lue dans un fichier")
    fireEvent.change(choice, { target: { value: "1" } })
    expect(screen.getByRole("heading", { name: "Essai" })).toBeTruthy()
  })

  it("says first that his data could leave, and what was not joined with it", async () => {
    const list = (image: string) => ({ title: "Cuisine", summary: "s", blocks: [{ type: "list", items: [{ title: "Four", image }] }] })
    const evidence = { ...DETAIL.evidence, withheld: ["neuf.example"], shows: [{ label: "Vrai", view: "page", from: "real", display: list("media:withheld") }, { label: "Vrai", view: "page", from: "blank", display: list("media:withheld") }] }
    answers["/api/v1/cards/card-1/extension"] = () => ({ body: { ...DETAIL, evidence } })
    render(<CardView card={card()} onAnswer={async () => {}} />)
    const choice = await screen.findByRole<HTMLSelectElement>("combobox", { name: "Exemples" })
    const read = document.body.textContent!
    expect(read.indexOf("Elle reçoit vos fichiers")).toBeLessThan(read.indexOf("Ce que vous verrez"))
    expect(read.indexOf("Elle reçoit vos fichiers")).toBe(read.lastIndexOf("Elle reçoit vos fichiers"))
    expect(read).toContain("sans joindre neuf.example : vous ne l’avez pas encore approuvé")
    // A word, and no request, where the site of a picture is not approved.
    expect(read).toContain("Image non chargée")
    expect(document.querySelector("img")).toBeNull()
    fireEvent.change(choice, { target: { value: "1" } })
    expect(document.body.textContent).toContain("sans aucune de vos données")
  })

  it("says what a new version does to his data before what he will see, with the rows that go", async () => {
    const data = { title: "Ce que cette version change dans vos données", digest: "d", changes: [
      { text: "« operation » : 1 ligne retirée.", warn: true, rows: ["id : 7 · label : PRLV\u202e Routex · cents : -5000"] }, { text: "« operation » : 1 ligne ajoutée." }] }
    answers["/api/v1/cards/card-1/extension"] = () => ({ body: { ...DETAIL, evidence: { ...DETAIL.evidence, data } } })
    render(<CardView card={card({ options: ["approve"] })} onAnswer={async () => {}} />)
    await screen.findByRole("button", { name: "Approuver" })
    const read = document.body.textContent!.replace(/\u00a0/g, " ")
    const order = ["Elle reçoit vos fichiers", data.title, "1 ligne retirée", "label : PRLV⟨U+202E⟩ Routex · cents : -5000", "1 ligne ajoutée", "Ce que vous verrez"].map((part) => read.indexOf(part))
    expect(order).toEqual([...order].sort((a, b) => a - b))
    expect(order[0]).toBeGreaterThan(-1)
    expect(read).not.toContain("retour")
  })

  it("counts the rows a program brings, and never says that he starts without any data", async () => {
    const data = { title: "Des lignes viennent du programme lui-même", changes: [{ text: "« rayon » : 12 lignes, écrites par le programme et non lues chez vous." }] }
    answers["/api/v1/cards/card-1/extension"] = () => ({ body: { ...DETAIL, base_version: undefined, evidence: { ...DETAIL.evidence, data, shows: [DETAIL.evidence.shows[0]] } } })
    render(<CardView card={card()} onAnswer={async () => {}} />)
    expect(await screen.findByRole("button", { name: "Approuver, sans les données déjà lues" })).toBeTruthy()
    const read = document.body.textContent!.replace(/\u00a0/g, " ")
    expect(read).toContain("« rayon » : 12 lignes, écrites par le programme")
    expect(read).not.toMatch(/sans aucune donnée|avant toute donnée/)
  })

  it("never counts among the tests that passed one that proves nothing", async () => {
    answers["/api/v1/cards/card-1/extension"] = () => ({ body: { ...DETAIL, evidence: { ...DETAIL.evidence, unproven: ["Ouvre la page"] } } })
    render(<CardView card={card()} onAnswer={async () => {}} />)
    expect(await screen.findByText("Le code : 1 fichier changé, 1 essai réussi, 1 essai qui ne vérifie rien")).toBeTruthy()
    expect(screen.getByText("Essais réussis : Deux relevés.")).toBeTruthy()
    expect(screen.getByText("Joués sans rien vérifier : Ouvre la page.")).toBeTruthy()
  })

  it("offers nothing but a refusal when it could not be read", async () => {
    render(<CardView card={card()} onAnswer={async () => {}} />)
    expect(await screen.findByText("Ce que la carte propose n’a pas pu être lu")).toBeTruthy()
    expect(screen.getAllByRole("button").map((b) => b.textContent)).toEqual(["Refuser"])
  })

  it("asks about the data when it takes the extension away", async () => {
    answers["/api/v1/cards/card-1/extension"] = () => ({ body: { ...DETAIL, removal: true, files: [], evidence: { data: { title: "Ce que deviennent ses données", changes: [{ text: "Gardées de côté, elles vont dans le dossier /srv/extensions-removed.", warn: true }] } } } })
    render(<CardView card={card({ options: ["approve", "approve_erase"] })} onAnswer={async () => {}} />)
    expect(await screen.findByRole("button", { name: "Retirer, garder ses données de côté" })).toBeTruthy()
    expect(screen.getByRole("button", { name: "Retirer et effacer ses données" })).toBeTruthy()
    expect(document.body.textContent).toContain("/srv/extensions-removed")
  })

  it("says why the owner’s data could not follow, in the server’s own words", async () => {
    answers["/api/v1/cards/card-1/answer"] = () => ({ status: 409, body: { code: "change_rejected", errors: [{ code: "extension_data", message: "Vos données ne peuvent pas prendre cette forme, rien n’a changé." }] } })
    const outcome = await answerAndDescribe(card(), "approve", () => {})
    expect(outcome).toMatchObject({ bad: true })
    expect(outcome!.text).toContain("rien n’a changé.")
  })
})

describe("the owner’s own pages", () => {
  it("are one list, with the address of each", async () => {
    const Probe = () => <p data-testid="pages">{useOwnPages().map((p) => `${p.label} ${p.href}`).join(", ")}</p>
    await act(async () => { render(<Probe />) })
    expect((await screen.findByTestId("pages")).textContent).toBe("Budget #page/budget/page")
    expect(pageHref("budget", "page", { month: null })).toBe("#page/budget/page")
  })
})

describe("readings that cross", () => {
  it("drops the older answer that arrives after the newer one", async () => {
    const waiting: ((v: unknown) => void)[] = []
    vi.stubGlobal("fetch", async (path: string) => {
      if (!path.endsWith("/view")) return reply(404, { code: "not_found" })
      return reply(200, await new Promise((resolve) => waiting.push(resolve)))
    })
    const meeting = (last_at: string) => [{ name: "morning", label: "Matin", when: "07:30", running: false, waiting: 0, last_at }]
    const of = (at: string) => ({ ...BUDGET, meetings: meeting(at) }) as never
    const answer = (summary: string) => ({ version: 1, display: { title: "Budget", summary, blocks: [] } })
    const { rerender } = render(<ViewBox of={of("1")} view="page" given={{}} page />)
    await act(async () => { rerender(<ViewBox of={of("2")} view="page" given={{}} page />) })
    expect(waiting).toHaveLength(2)
    await act(async () => { waiting[1](answer("Après le rendez-vous.")) })
    await act(async () => { waiting[0](answer("Avant.")) })
    expect(await screen.findByText("Après le rendez-vous.")).toBeTruthy()
    expect(screen.queryByText("Avant.")).toBeNull()
  })
})

const ASIDE = { folder: "budget-2026-12-24T10h00h00", id: "budget", title: "Budget", at: "2026-12-24T10:00:00", size: 40_960, tables: [["line", 2]], state: "active" }

describe("the data set aside", () => {
  const admin = async () => {
    const { AsideScreen } = await import("./aside")
    render(<AsideScreen />)
  }

  it("lists it with its downloads, asks before erasing, and prepares the card that brings it back", async () => {
    let items: object[] = [ASIDE]
    const sent: string[] = []
    answers["/api/v1/extensions-aside"] = () => ({ body: { items } })
    answers[`/api/v1/extensions-aside/${ASIDE.folder}/erase`] = () => { sent.push("erase"); items = []; return { status: 204 } }
    answers[`/api/v1/extensions-aside/${ASIDE.folder}/restore`] = () => { sent.push("restore"); return { status: 201, body: { card_id: "card-9" } } }
    await admin()
    expect(await screen.findByRole("link", { name: "Tout, en SQLite" })).toHaveProperty("href", expect.stringContaining(`/extensions-aside/${ASIDE.folder}/export`))
    expect(screen.getByRole("link", { name: "line, en CSV (2 lignes)" })).toBeTruthy()
    expect(screen.getByText(/40 Ko/)).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Effacer pour de bon" }))
    expect(sent).toEqual([])
    fireEvent.click(await screen.findByRole("button", { name: "Annuler" }))
    fireEvent.click(screen.getByRole("button", { name: "Remettre ces données" }))
    await waitFor(() => expect(location.hash).toBe("#aujourdhui"))
    fireEvent.click(screen.getByRole("button", { name: "Effacer pour de bon" }))
    fireEvent.click(await screen.findByRole("button", { name: "Oui, effacer" }))
    expect(await screen.findByText("Aucune donnée de côté.")).toBeTruthy()
    expect(sent).toEqual(["restore", "erase"])
  })

  it("tells apart two of the same minute, in the list and before erasing, with where each comes from", async () => {
    const at = "2026-12-24T10:00:07"
    answers["/api/v1/extensions-aside"] = () => ({ body: { items: [
      { ...ASIDE, folder: "budget-2026-12-24T10h00h07-2", at, version: 3 },
      { ...ASIDE, folder: "budget-2026-12-24T10h00h07", at },
    ] } })
    await admin()
    const [second, first] = await screen.findAllByRole("listitem")
    expect(second.textContent).toContain("10:00:07 (n° 2)")
    expect(second.textContent).toContain("Version 3")
    expect(first.textContent).not.toContain("n°")
    expect(first.textContent).toContain("Origine inconnue")
    fireEvent.click(within(second).getByRole("button", { name: "Effacer pour de bon" }))
    expect(within(second).getByRole("group").textContent).toContain("10:00:07 (n° 2)")
  })

  it("says what to do without an extension in service", async () => {
    answers["/api/v1/extensions-aside"] = () => ({ body: { items: [{ ...ASIDE, state: "none", back: 3 }] } })
    await admin()
    expect(await screen.findByText(/Demandez au Coordinateur de la réécrire, ou revenez à la version 3/)).toBeTruthy()
    expect(screen.queryByRole("button", { name: "Remettre ces données" })).toBeNull()
    expect(screen.getByRole("button", { name: "Revenir à la version 3" })).toBeTruthy()
  })

  it("shows on the card of a return what is replaced, and nothing about rights or code", async () => {
    answers["/api/v1/cards/card-1/extension"] = () => ({ body: { ...DETAIL, restores: true, evidence: { data: { title: "Ce que ce retour remplace", changes: [{ text: "« line » : 2 lignes aujourd’hui, remplacées par 1 ligne.", warn: true }] } } } })
    render(<ExtensionRequest card={card()} sending={false} onAnswer={() => {}} />)
    expect(await screen.findByText(/remplacées par 1 ligne/)).toBeTruthy()
    expect(screen.queryByText("Ce qu’elle peut faire")).toBeNull()
    expect(screen.queryByText(/Empreinte de la version/)).toBeNull()
  })
})

describe("a button that acts outside", () => {
  const ASK = { id: "q1", extension: "Budget", button: "Envoyer le total", target: "l’outil « send » du serveur maison", fields: [{ name: "text", value: "a⟨U+202E⟩b\nsecond line", data: false }] }
  const BUTTONS = { ...PAGE, do: [{ tool: "ring", label: "Envoyer le total", with: {}, asks: [] }] }
  const presses = () => sent.filter((s) => s.path.endsWith("/press"))
  const replies = () => sent.filter((s) => s.path.endsWith("/questions/app%3Aq1")).map((s) => s.body)
  const WAITING = { id: "app:q1", from: "Budget", text: "Envoyer ? « Envoyer le total » vers le serveur", kind: "app" as const }

  beforeEach(() => { answers["/api/v1/extensions/budget/view"] = () => ({ body: { version: 1, display: BUTTONS } }) })

  it("shows all that would leave, and answers under the name of the question", async () => {
    answers["/api/v1/extensions/budget/press"] = () => ({ body: { question: { id: "app:q1", from: "Budget", text: "Envoyer ?", kind: "app", detail: ASK } } })
    answers["/api/v1/questions/app%3Aq1"] = () => ({ body: { said: "Envoyé." } })
    await open()
    fireEvent.click(await screen.findByRole("button", { name: "Envoyer le total" }))
    const dialog = await popup("[data-section=question-box]")
    expect(dialog.getByText("l’outil « send » du serveur maison")).toBeTruthy()
    expect(document.querySelector("[data-section=question-box] pre")!.textContent).toBe("a⟨U+202E⟩b\nsecond line")
    const box = dialog.getByRole("checkbox", { hidden }) as HTMLInputElement
    expect(box.checked).toBe(false)
    fireEvent.click(box)
    await act(async () => { fireEvent.click(dialog.getByRole("button", { name: "Envoyer", hidden })) })
    expect(replies()).toEqual([{ reply: "allow", always: true }])
    expect(await screen.findByText("Envoyé.")).toBeTruthy()
    expect(document.querySelector("[data-section=question-box]")).toBeNull()
  })

  it("sends nothing when he says no, ticked or not", async () => {
    answers["/api/v1/extensions/budget/press"] = () => ({ body: { question: { id: "app:q1", from: "Budget", text: "Envoyer ?", kind: "app", detail: ASK } } })
    answers["/api/v1/questions/app%3Aq1"] = () => ({ body: { said: "Rien n’est parti." } })
    await open()
    fireEvent.click(await screen.findByRole("button", { name: "Envoyer le total" }))
    const dialog = await popup("[data-section=question-box]")
    fireEvent.click(dialog.getByRole("checkbox", { hidden }))
    await act(async () => { fireEvent.click(dialog.getByRole("button", { name: "Ne pas envoyer", hidden })) })
    expect(replies()).toEqual([{ reply: "refuse" }])
  })

  it("presses once for two clicks", async () => {
    let reply!: (value: { body: unknown }) => void
    answers["/api/v1/extensions/budget/press"] = () => new Promise((done) => { reply = done })
    await open()
    const button = await screen.findByRole("button", { name: "Envoyer le total" })
    await act(async () => { fireEvent.click(button) })
    await act(async () => { fireEvent.click(button) })
    expect(presses()).toHaveLength(1)
    await act(async () => { reply({ body: { said: "Noté." } }) })
  })

  it("answers nothing when he only closes the question: it waits on Aujourd’hui", async () => {
    answers["/api/v1/extensions/budget/press"] = () => ({ body: { question: { id: "app:q1", from: "Budget", text: "Envoyer ?", kind: "app", detail: ASK } } })
    await open()
    fireEvent.click(await screen.findByRole("button", { name: "Envoyer le total" }))
    await popup("[data-section=question-box]")
    await act(async () => { fireEvent.keyDown(document.querySelector("[data-section=question-box]")!, { key: "Escape" }) })
    expect(document.querySelector("[data-section=question-box]")).toBeNull()
    expect(replies()).toEqual([])
  })

  it("is listed on Aujourd’hui, read there whole and answered", async () => {
    answers["/api/v1/questions/app%3Aq1"] = () => ({ body: { sent: "Bosco : la demande a été reçue." } })
    await act(async () => { render(<EngineToday data={{ tasks: [], cards: [], questions: [{ ...WAITING, detail: { ...ASK, changed: false } }], at: new Date() }} reread={() => {}} onSignedOut={() => {}} />) })
    expect(screen.getByRole("heading", { level: 1, name: "1 chose vous attend." })).toBeTruthy()
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Voir la demande" })) })
    const dialog = await popup("[data-section=question-box]")
    await act(async () => { fireEvent.click(dialog.getByRole("button", { name: "Envoyer", hidden })) })
    expect(replies()).toEqual([{ reply: "allow", always: false }])
    expect(screen.getByText("Bosco : la demande a été reçue.")).toBeTruthy()
  })

  it("says why a send that waits can no longer leave, and only takes it off", async () => {
    answers["/api/v1/questions/app%3Aq1"] = () => ({ body: { said: "Rien n’est parti." } })
    await act(async () => { render(<EngineToday data={{ tasks: [], cards: [], questions: [{ ...WAITING, detail: { ...ASK, changed: false, over: "Bosco n’a plus le fichier : déposez-le de nouveau." } }], at: new Date() }} reread={() => {}} onSignedOut={() => {}} />) })
    expect(screen.getByText(/déposez-le de nouveau/)).toBeTruthy()
    expect(screen.queryByRole("button", { name: "Voir la demande" })).toBeNull()
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Retirer" })) })
    expect(replies()).toEqual([{ reply: "refuse" }])
  })

  it("says an unknown outcome as an alert, in Bosco’s words", async () => {
    answers["/api/v1/extensions/budget/press"] = () => ({ body: { warn: "Résultat inconnu : la demande est partie." } })
    await open()
    fireEvent.click(await screen.findByRole("button", { name: "Envoyer le total" }))
    expect((await screen.findByRole("alert")).textContent).toContain("Résultat inconnu")
  })

  it("never says that nothing was done once a reply was lost", async () => {
    let times = 0
    answers["/api/v1/extensions/budget/press"] = () => (times++ ? { status: 401, body: { code: "unauthorized" } } : new TypeError("network"))
    await open()
    fireEvent.click(await screen.findByRole("button", { name: "Envoyer le total" }))
    const said = (await screen.findByRole("alert")).textContent!
    expect(said).toContain("on ne sait pas si c’est fait")
    expect(said).not.toContain("Rien n’a été fait")
  })
})

describe("after a button that acts outside", () => {
  const ASK = { id: "q1", extension: "Budget", button: "Envoyer le total", target: "l’outil « send » du serveur maison", fields: [{ name: "text", value: "12", data: false }] }
  const BUTTONS = { ...PAGE, do: [{ tool: "ring", label: "Envoyer le total", with: {}, asks: [] }] }
  const presses = () => sent.filter((s) => s.path.endsWith("/press")).map((s) => s.body as Record<string, unknown>)
  const press = async () => { fireEvent.click(await screen.findByRole("button", { name: "Envoyer le total" })) }

  beforeEach(() => { answers["/api/v1/extensions/budget/view"] = () => ({ body: { version: 1, display: BUTTONS } }) })

  it("is an unknown outcome once both replies are lost, and only asks with an answer that sends nothing", async () => {
    let times = 0
    answers["/api/v1/extensions/budget/press"] = () => ({ body: { question: { id: "app:q1", from: "Budget", text: "Envoyer ?", kind: "app", detail: ASK } } })
    answers["/api/v1/questions/app%3Aq1"] = () => (++times < 3 ? new TypeError("network") : { body: { said: "Envoyé." } })
    await open()
    await press()
    const dialog = await popup("[data-section=question-box]")
    await act(async () => { fireEvent.click(dialog.getByRole("button", { name: "Envoyer", hidden })) })
    expect(dialog.getByText("Résultat inconnu")).toBeTruthy()
    expect(dialog.queryByText("Rien n’est encore parti.")).toBeNull()
    expect(dialog.queryByRole("button", { name: "Ne pas envoyer", hidden })).toBeNull()
    expect(dialog.queryByRole("button", { name: "Envoyer", hidden })).toBeNull()
    await act(async () => { fireEvent.click(dialog.getByRole("button", { name: "Demander à Bosco ce qu’il en est", hidden })) })
    expect(presses()).toHaveLength(1)
    expect(sent.at(-2)!.body).toEqual({ reply: "refuse" })
    expect(await screen.findByText("Envoyé.")).toBeTruthy()
  })

  it("no longer says that nothing left once his agreement is on its way", async () => {
    let reply!: (value: { body: unknown }) => void
    answers["/api/v1/extensions/budget/press"] = () => ({ body: { question: { id: "app:q1", from: "Budget", text: "Envoyer ?", kind: "app", detail: ASK } } })
    answers["/api/v1/questions/app%3Aq1"] = () => new Promise((done) => { reply = done })
    await open()
    await press()
    const dialog = await popup("[data-section=question-box]")
    expect(dialog.getByText("Rien n’est encore parti.")).toBeTruthy()
    await act(async () => { fireEvent.click(dialog.getByRole("button", { name: "Envoyer", hidden })) })
    expect(dialog.queryByText("Rien n’est encore parti.")).toBeNull()
    expect(dialog.getByText("Envoi en cours : la demande est peut-être déjà partie.")).toBeTruthy()
    await act(async () => { reply({ body: { said: "Envoyé." } }) })
  })

  it("keeps a card of Aujourd’hui that has nothing left to show while Bosco has a warning on it", async () => {
    let pressed = false
    answers["/api/v1/extensions/budget/view"] = () => ({ body: pressed ? { version: 1 } : { version: 1, display: BUTTONS } })
    answers["/api/v1/extensions/budget/press"] = () => { pressed = true; return { body: { warn: "Résultat inconnu : la demande est partie." } } }
    await act(async () => { render(<TodayViews />) })
    await act(async () => { fireEvent.click(await screen.findByRole("button", { name: "Envoyer le total" })) })
    expect(screen.getByRole("alert").textContent).toContain("Résultat inconnu")
  })

  it("shows Bosco’s sentence apart, and the extension’s answer as the extension’s", async () => {
    answers["/api/v1/extensions/budget/press"] = () => ({ body: { said: "Rien n’a été fait.", sent: "Bosco : la demande a été reçue." } })
    await open()
    await press()
    const own = await screen.findByRole("group", { name: "Réponse de l’extension Budget" })
    expect(own.textContent).toContain("Rien n’a été fait")
    expect(own.textContent).not.toContain("la demande a été reçue")
    expect(screen.getByText("Bosco : la demande a été reçue.")).toBeTruthy()
  })
})

describe("a request of the extension’s own", () => {
  const ASK = { id: "q1", extension: "Budget", button: "Clore", target: "l’adresse POST https://a.example/items/7/close", request: { covers: "POST https://a.example/items/*/close", secrets: [{ header: "X-Key", secret: "meteo", before: "", after: "" }, { header: "Authorization", secret: "x", before: "Bearer", after: "" }] }, fields: [{ name: "Corps (JSON)", value: '{\n  "n": 1\n}', data: true }] }

  it("shows the address, which secret goes, and what the box would cover", async () => {
    answers["/api/v1/extensions/budget/view"] = () => ({ body: { version: 1, display: { ...PAGE, do: [{ tool: "ring", label: "Clore", with: {}, asks: [] }] } } })
    answers["/api/v1/extensions/budget/press"] = () => ({ body: { question: { id: "app:q1", from: "Budget", text: "Envoyer ?", kind: "app", detail: ASK } } })
    await open()
    fireEvent.click(await screen.findByRole("button", { name: "Clore" }))
    await popup("[data-section=question-box]")
    const said = document.querySelector("[data-section=question-box]")!.textContent!
    expect(said).toContain("l’adresse POST https://a.example/items/7/close")
    expect(said).toContain("En-tête X-Key : votre secret « meteo »")
    expect(said).toContain("à toute adresse couverte par « POST https://a.example/items/*/close »")
    expect(said).toContain("En-tête Authorization : Bearer + votre secret « x » (sa valeur n’est pas montrée)")
    expect(said).toContain("Chaque * désigne n’importe quel élément à cette place ; les paramètres après « ? » sont libres.")
  })
})

describe("a page a workflow writes in", () => {
  it("is read again, without a reload, when the list says something was written", async () => {
    let written = 1, views = 0
    answers["/api/v1/extensions"] = () => ({ body: { items: [{ ...BUDGET, written }] } })
    answers["/api/v1/extensions/budget/view"] = () => ({ body: { version: 1, display: { ...PAGE, summary: `lecture ${++views}` } } })
    await open()
    expect(await screen.findByText("lecture 1")).toBeTruthy()
    written = 2
    await act(async () => { await refreshExtensions() })
    expect(await screen.findByText("lecture 2")).toBeTruthy()
  })
})

describe("a view that reaches outside, once a workflow wrote", () => {
  it("is not read by itself: it says there is new data and waits for his press", async () => {
    let written = 1, views = 0
    const items = () => [{ ...BUDGET, written, views: BUDGET.views.map((v) => ({ ...v, held: true })) }]
    answers["/api/v1/extensions"] = () => ({ body: { items: items() } })
    answers["/api/v1/extensions/budget/view"] = () => ({ body: { version: 1, display: { ...PAGE, summary: `lecture ${++views}` } } })
    await open()
    expect(await screen.findByText("lecture 1")).toBeTruthy()
    written = 2
    await act(async () => { await refreshExtensions() })
    expect(views).toBe(1)
    expect(screen.getByText("Nouvelles données")).toBeTruthy()
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Actualiser" })) })
    expect(views).toBe(2)
    expect(screen.queryByText("Nouvelles données")).toBeNull()
  })
})

describe("a view that waits for his press", () => {
  it("is not read by a rendez-vous that ends, nor by a change of version", async () => {
    let written = 1, version = 1, last_at = "2026-12-24T07:30:00Z", views = 0
    const items = () => [{ ...BUDGET, written, version, meetings: [{ name: "digest", title: "Veille", when: "07:30", paused: false, running: false, waiting: 0, last_at }], views: BUDGET.views.map((v) => ({ ...v, held: true })) }]
    answers["/api/v1/extensions"] = () => ({ body: { items: items() } })
    answers["/api/v1/extensions/budget/view"] = () => ({ body: { version, display: { ...PAGE, summary: `lecture ${++views}` } } })
    await open()
    expect(await screen.findByText("lecture 1")).toBeTruthy()
    written = 2
    await act(async () => { await refreshExtensions() })
    last_at = "2026-12-24T08:30:00Z"
    await act(async () => { await refreshExtensions() })
    version = 2
    await act(async () => { await refreshExtensions() })
    expect(views).toBe(1)
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Actualiser" })) })
    expect(views).toBe(2)
  })
})
