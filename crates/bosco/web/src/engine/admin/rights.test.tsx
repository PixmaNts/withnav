// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { RightsScreen } from "./rights"

type Call = { method: string; path: string; body: unknown; headers: Record<string, string> }

function serve(route: (call: Call) => { status: number; body?: unknown }) {
  const calls: Call[] = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const call: Call = {
      method: init?.method ?? "GET",
      path: String(input),
      body: init?.body ? JSON.parse(String(init.body)) : null,
      headers: Object.fromEntries(new Headers(init?.headers).entries()),
    }
    calls.push(call)
    const { status, body } = route(call)
    return {
      ok: status < 300,
      status,
      headers: new Headers({ "content-type": status < 300 ? "application/json" : "application/problem+json" }),
      json: async () => body ?? null,
    } as Response
  }))
  return calls
}

const RULE = {
  id: 4, action: "mcp__searxng__search", pattern: "*", scope: "everyone", personas: ["shopper", "budget"],
  origin: "always", created_at: "2026-12-01T10:00:00Z", affects: ["recherche"],
}
const FOLDER_RULE = {
  id: 7, action: "write", pattern: "/srv/budget/note.md", scope: "persona_folder", folder: "/srv/budget",
  personas: ["budget"], origin: "manual", created_at: "2026-12-02T10:00:00Z", last_used_at: "2026-12-03T10:00:00Z", affects: [],
}
const TOOL = {
  workflow: "recherche", persona: "shopper", state: "enabled", version: 2, kind: "tool", target: "searxng/search",
  approved_at: 1_796_806_800_000, steps: ["search"], pinned: false, unfinished_runs: 1,
}
const EXECUTE = { workflow: "classeur", persona: "budget", state: "enabled", version: 1, kind: "execute", target: "budget", pinned: true, unfinished_runs: 0 }
const WITHDRAWN = { ...TOOL, workflow: "ancien", withdrawn_at: 1_796_900_000_000 }
const BROAD = { ...RULE, id: 9, action: "mcp__searxng__*", affects: [] }
const AGENT = {
  workflow: "redacteur", persona: "budget", state: "enabled", version: 3, active: true,
  approved_at: 1_796_806_800_000, step: "rediger", tools: ["bash", "write", "workflow:classeur"],
}
const CALLED = {
  ...EXECUTE,
  callers: [
    { workflow: "appelant", call_steps: ["classer"], agent_steps: [] },
    { workflow: "redacteur", call_steps: [], agent_steps: ["rediger"] },
  ],
}
const VIEW = { rules_available: true, rules: [RULE, FOLDER_RULE], workflows: [TOOL, EXECUTE, WITHDRAWN], agent_tools: [], apps: [] }

const show = () => render(<RightsScreen notify={vi.fn()} />)
const item = (id: string) => document.querySelector(`[data-right="${id}"]`) as HTMLElement
const withdraw = (id: string) => fireEvent.click(within(item(id)).getByRole("button", { name: /^Retirer/ }))
const confirm = () => fireEvent.click(screen.getByRole("button", { name: "Confirmer le retrait" }))

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

describe("Droits", () => {
  it("lists each right with its pattern, scope, origin and last use, per persona and per workflow", async () => {
    serve(() => ({ status: 200, body: VIEW }))
    show()
    await screen.findByText("/srv/budget/note.md")
    expect(item("rule-7").textContent).toMatch(/write.*budget.*dans son dossier.*ajoutée à la main/is)
    expect(item("rule-7").textContent).toMatch(/Dernier usage enregistré/)
    expect(item("rule-4").textContent).toMatch(/tous les personas.*« Toujours »/is)
    expect(item("rule-4").textContent).toMatch(/Aucun usage enregistré/)
    expect(item("execute-classeur-budget").textContent).toMatch(/classeur.*épinglé/is)
    expect(item("tool-recherche-searxng/search").textContent).toMatch(/searxng\/search.*version 2/is)
    expect(screen.getByRole("heading", { name: "Par persona" })).toBeTruthy()
    expect(screen.getByRole("heading", { name: "Par workflow" })).toBeTruthy()
    // A withdrawn right is kept in sight, with no button: nothing here gives it back.
    expect(item("tool-ancien-searxng/search").textContent).toMatch(/Retiré le/)
    expect(within(item("tool-ancien-searxng/search")).queryByRole("button")).toBeNull()
    expect(screen.queryByRole("button", { name: /Ajouter|Rétablir|Autoriser/ })).toBeNull()
  })

  it("says what stops working, and withdraws a workflow's tool only once confirmed", async () => {
    let view: unknown = VIEW
    const calls = serve((call) => {
      if (call.method === "GET") return { status: 200, body: view }
      view = { ...VIEW, workflows: [EXECUTE] }
      return { status: 204 }
    })
    show()
    await screen.findByText("/srv/budget/note.md")
    withdraw("tool-recherche-searxng/search")
    const warning = item("tool-recherche-searxng/search").textContent
    expect(warning).toMatch(/workflow actif « recherche »/)
    expect(warning).toMatch(/search.*échoueront/s)
    expect(warning).toMatch(/1 exécution non terminée/)
    expect(warning).not.toMatch(/définitif/)
    expect(warning).toMatch(/acceptez la proposition qui nomme ce droit/)
    fireEvent.click(screen.getByRole("button", { name: "Annuler" }))
    expect(calls.filter((call) => call.method !== "GET")).toEqual([])

    withdraw("tool-recherche-searxng/search")
    confirm()
    await waitFor(() => expect(item("tool-recherche-searxng/search")).toBeNull())
    const [write] = calls.filter((call) => call.method !== "GET")
    expect(write).toMatchObject({ method: "POST", path: "/api/v1/admin/rights/workflows/recherche/withdraw", body: { kind: "tool", target: "searxng/search" } })
    expect(write.headers["x-bosco-request"]).toBe("1")
  })

  it("names a native tool, and withdraws it under its own name", async () => {
    const NATIVE = { ...TOOL, workflow: "lire", target: "native:read", steps: ["page"] }
    const calls = serve((call) => (call.method === "GET" ? { status: 200, body: { ...VIEW, workflows: [NATIVE, { ...NATIVE, workflow: "vieux", withdrawn_at: 1_796_900_000_000 }] } } : { status: 204 }))
    show()
    await screen.findByText("/srv/budget/note.md")
    expect(item("tool-lire-native:read").textContent).toMatch(/lire : appeler l’outil natif read/)
    expect(item("tool-vieux-native:read").textContent).toMatch(/vieux : appeler l’outil natif read\. Retiré le/)
    withdraw("tool-lire-native:read")
    expect(item("tool-lire-native:read").textContent).toMatch(/ne pourra plus appeler l’outil natif read.*page.*échoueront/s)
    confirm()
    await waitFor(() => expect(calls.some((call) => call.method === "POST")).toBe(true))
    expect(calls.find((call) => call.method === "POST")).toMatchObject({ path: "/api/v1/admin/rights/workflows/lire/withdraw", body: { kind: "tool", target: "native:read" } })
  })

  it("names the kind of action an Always lets through, in French", async () => {
    const DANGER = { ...RULE, id: 11, action: "danger", pattern: "git_history", affects: [] }
    serve(() => ({ status: 200, body: { ...VIEW, rules: [DANGER] } }))
    show()
    await screen.findByText(/Actions à risque : historique git/)
    expect(item("rule-11").textContent).not.toMatch(/danger|git_history/)
    withdraw("rule-11")
    expect(item("rule-11").textContent).toMatch(/vous la demandera.*« Décision ».*refusée/s)
    expect(item("rule-11").textContent).not.toMatch(/danger|git_history/)
  })

  it("removes a saved rule, naming the workflows it may stop", async () => {
    const calls = serve((call) => (call.method === "GET" ? { status: 200, body: VIEW } : { status: 204 }))
    show()
    await screen.findByText("/srv/budget/note.md")
    withdraw("rule-4")
    expect(item("rule-4").textContent).toMatch(/vous poser la question/)
    expect(item("rule-4").textContent).toMatch(/recherche/)
    confirm()
    await waitFor(() => expect(calls.some((call) => call.method === "DELETE" && call.path === "/api/v1/admin/rights/rules/4")).toBe(true))
  })

  it("names the workflows that call the one a persona may no longer execute", async () => {
    serve(() => ({ status: 200, body: { ...VIEW, workflows: [CALLED] } }))
    show()
    await screen.findByText("/srv/budget/note.md")
    withdraw("execute-classeur-budget")
    const warning = item("execute-classeur-budget").textContent
    expect(warning).toMatch(/« appelant ».*classer.*échoueront/s)
    expect(warning).toMatch(/« redacteur ».*rediger.*n’auront plus cet outil/s)
    expect(warning).toMatch(/exécutions de « classeur » déjà lancées continuent/)
    expect(warning).not.toMatch(/Les exécutions déjà lancées continuent/)
  })

  it("lists agent step tools read-only and says how to stop them", async () => {
    serve(() => ({ status: 200, body: { ...VIEW, rules: [], workflows: [], agent_tools: [AGENT] } }))
    show()
    const listed = await screen.findByRole("region", { name: "Outils des étapes d’agent" })
    expect(listed.textContent).toMatch(/redacteur.*rediger.*bash, write, workflow:classeur.*version 3/s)
    expect(listed.textContent).toMatch(/ne peut pas les retirer/)
    expect(listed.textContent).toMatch(/pause.*version sans ces outils/s)
    expect(listed.textContent).toMatch(/déjà commencée/)
    expect(within(listed).queryByRole("button")).toBeNull()
    expect(screen.queryByText(/Aucun workflow ne détient de droit sur un outil/)).toBeNull()
  })

  it("does not promise a refusal after removing a saved rule, and names what still covers it", async () => {
    serve((call) => (call.method === "GET"
      ? { status: 200, body: { ...VIEW, rules: [{ ...RULE, covered_by: [9] }, BROAD, FOLDER_RULE] } }
      : { status: 204 }))
    const notify = vi.fn()
    render(<RightsScreen notify={notify} />)
    await screen.findByText("/srv/budget/note.md")
    withdraw("rule-4")
    const warning = item("rule-4").textContent
    expect(warning).toMatch(/peut encore autoriser.*mcp__searxng__\*/s)
    expect(warning).toMatch(/retirée pour tous les personas qu’elle atteint : shopper, budget/)
    confirm()
    await waitFor(() => expect(notify).toHaveBeenCalledWith(expect.objectContaining({ tone: "ok" })))
    const [{ text }] = notify.mock.calls.at(-1)!
    expect(text).not.toMatch(/refus vaut/)
    expect(text).toMatch(/Règle retirée/)
  })

  it("says why a withdrawal failed and reads the list again", async () => {
    const calls = serve((call) => (call.method === "GET" ? { status: 200, body: VIEW } : { status: 404, body: { code: "not_found" } }))
    const notify = vi.fn()
    render(<RightsScreen notify={notify} />)
    await screen.findByText("/srv/budget/note.md")
    withdraw("rule-7")
    confirm()
    await waitFor(() => expect(notify).toHaveBeenCalledWith(expect.objectContaining({ tone: "bad", text: expect.stringMatching(/n’est plus là/) })))
    expect(calls.filter((call) => call.method === "GET")).toHaveLength(2)
  })

  it("says when the saved rules cannot be listed and when there is nothing", async () => {
    serve(() => ({ status: 200, body: { rules_available: false, rules: [], workflows: [], agent_tools: [], apps: [] } }))
    show()
    expect(await screen.findByText(/conversations ne sont pas servies/)).toBeTruthy()
  })
})

describe("boutons qui envoient sans demander", () => {
  const WAIVER = { id: 3, app_id: "notes", title: "Notes", button: "Sonner", target: "l’outil « send » du serveur maison", granted_at: 1_796_806_800_000 }

  it("lists each with its button and target, and takes one back once confirmed", async () => {
    let view: unknown = { ...VIEW, apps: [WAIVER] }
    const calls = serve((call) => {
      if (call.method === "GET") return { status: 200, body: view }
      view = VIEW
      return { status: 204 }
    })
    show()
    await screen.findByText("/srv/budget/note.md")
    expect(item("waiver-3").textContent).toMatch(/Notes : bouton « Sonner », vers l’outil « send » du serveur maison/)
    withdraw("waiver-3")
    confirm()
    await waitFor(() => expect(item("waiver-3")).toBeNull())
    const [write] = calls.filter((call) => call.method !== "GET")
    expect(write).toMatchObject({ method: "DELETE", path: "/api/v1/admin/rights/apps/3" })
    expect(screen.getByText(/Aucun : chaque bouton/)).toBeTruthy()
  })
})

describe("un bouton qui tient deux « Ne plus demander »", () => {
  const ONE = { id: 3, app_id: "notes", title: "Notes", button: "Sonner", target: "l’adresse POST https://a.example/items/*/close", granted_at: 1_796_806_800_000 }
  const TWO = { ...ONE, id: 4, target: "l’adresse POST https://a.example/echo" }

  it("names the destination withdrawn and does not promise the button asks from now on", async () => {
    let view: unknown = { ...VIEW, apps: [ONE, TWO] }
    serve((call) => {
      if (call.method === "GET") return { status: 200, body: view }
      view = { ...VIEW, apps: [TWO] }
      return { status: 204 }
    })
    const notify = vi.fn()
    render(<RightsScreen notify={notify} />)
    await screen.findByText("/srv/budget/note.md")
    expect(item("waiver-3").textContent).toContain("Chaque * désigne n’importe quel élément à cette place ; les paramètres après « ? » sont libres.")
    expect(item("waiver-4").textContent).not.toContain("Chaque *")
    withdraw("waiver-3")
    expect(item("waiver-3").textContent).toContain("avant d’envoyer à l’adresse POST https://a.example/items/*/close")
    confirm()
    await waitFor(() => expect(item("waiver-3")).toBeNull())
    expect(notify).toHaveBeenLastCalledWith({ tone: "ok", text: "Droit retiré pour l’adresse POST https://a.example/items/*/close : le bouton vous demandera avant d’envoyer là." })
  })
})
