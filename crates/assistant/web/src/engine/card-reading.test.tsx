// @vitest-environment jsdom
import { cleanup, render, screen, within } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import type { CardChange, EngineCard } from "./api"
import { CardView } from "./cards"

/** A pending proposal as the engine sends it, for a workflow with these steps. */
function proposal(steps: unknown[], change: Partial<CardChange> = {}, more: object = {}): EngineCard {
  const definition = JSON.stringify({ lang: 1, kind: "workflow", id: "jardin", persona: "shopper", mode: "parallel", sensitivity: "private",
    subscribe: [{ event: "clock.cron@1", expression: "0 7 * * *", timezone: "Europe/Paris", catch_up: "once" }], limits: { allowance_s: 60, runs_per_day: 2 }, steps, outputs: {}, ...more }, null, 2)
  return {
    id: "card-1", state: "pending", subject: { kind: "change", change_id: "c" }, request: {}, options: ["approve"], urgent: false,
    binding: "7c1e90ab".padEnd(64, "0"), created_at: "2026-12-23T07:00:00Z", expires_at: "2099-12-30T07:20:00Z",
    change: { target_kind: "workflow", target_id: "jardin", version: 1, proposed_hash: "", rights_delta: { added: [], removed: [] }, withdrawn_rights: [], affected_readers: [],
      sentence: "Chaque jour à 07:00 (Europe/Paris) : vous crée la tâche « Arroser les plantes ».",
      starts: "Chaque jour à 07:00 (Europe/Paris)", does: "Vous crée la tâche « Arroser les plantes ».", definition, ...change },
  }
}
const water = { id: "eau", task: { create: { assignee: "owner", title: "'Arroser les plantes'", category: "maison", data: {} } } }
const lookup = { id: "read", tool: { server: "banque", name: "transactions", arguments: { months: "6" }, result: { rows: { type: "integer" } } } }
const show = (card: EngineCard) => render(<CardView card={card} onAnswer={async () => {}} />)
const article = () => screen.getByRole("article", { name: "Carte à décider" })
/** What is read without opening anything, one string per line of the card. */
function open(): string {
  const copy = article().cloneNode(true) as HTMLElement
  for (const folded of copy.querySelectorAll("details > :not(summary)")) folded.remove()
  return copy.textContent!.replace(/\u00a0/g, " ")
}
const mayDo = () => within(screen.getByRole("region", { name: "Ce qu’il peut faire" })).getAllByRole("listitem").map((li) => li.textContent!.replace(/\u00a0/g, " "))

afterEach(cleanup)

describe("an approval card", () => {
  it("says what will happen, then when, then what it may do, and folds the definition", () => {
    show(proposal([water]))
    const text = open()
    const order = ["Vous crée la tâche « Arroser les plantes ».", "Chaque jour à 07:00 (Europe/Paris)", "Ce qu’il peut faire", "Autres workflows affectés : aucun", "Le détail exact", "Réponse attendue avant"].map((words) => text.indexOf(words))
    expect(order).toEqual([...order].sort((a, b) => a - b))
    expect(order.every((i) => i >= 0)).toBe(true)
    expect(text).not.toContain("'Arroser")
    expect(text).not.toContain('"lang"')
    expect(mayDo()).toEqual(["Crée une tâche pour vous.", "N’appelle aucun outil et n’interroge aucun modèle.", "Tourne au plus 2 exécutions par jour."])
    const detail = document.querySelector("[data-card-detail]")!
    expect(detail.hasAttribute("open")).toBe(false)
    expect(detail.textContent).toContain('"lang": 1')
    expect(detail.textContent).toContain("7c1e90ab")
  })

  it("names what leaves Bosco: tools, addresses, models, personas and what they cost", () => {
    show(proposal([
      lookup,
      { id: "page", tool: { native: "fetch", arguments: { url: "'https://x.test'" }, text: { max_bytes: 100, too_long: "refuse" } } },
      { id: "ask", agent: { goal: "Résume.", arguments: {}, tools: ["bash", "read"], max_turns: 3, max_output_tokens: 64, timeout_s: 15 } },
      { id: "sort", model: "vendor/m", decide: { question: "Urgent ?", arguments: {}, answers: { oui: [], unsure: [] } } },
      { id: "sum", transform: { program: "1", arguments: {}, result: { n: { type: "integer" } } } },
      { id: "pick", ask: { context: "1", options: ["garder", "jeter"], on_answer: { garder: [], jeter: [] }, on_refused: [] } },
    ], { rights_delta: { added: ["mcp:banque/transactions", "native:fetch"], removed: [] } }))
    expect(mayDo()).toEqual([
      "Appelle l’outil transactions du serveur banque, au nom de Shopper, si une règle écrite l’autorise.",
      "Lit des pages web, aux seules adresses qu’une règle écrite autorise.",
      "Fait travailler Shopper avec les outils bash, read : 3 tours au plus, 64 jetons de réponse, 15 s. Avec bash, il peut agir à l’extérieur.",
      "Pose une question à un modèle (vendor/m).",
      "Fait un calcul, sans fichier ni réseau.",
      "S’arrête pour vous demander de choisir : garder ou jeter. Refuser ou laisser la carte expirer suit le chemin du refus, qui ne fait rien.",
      "Si l’issue d’un appel d’outil est inconnue, l’exécution s’arrête et l’appel n’est jamais renvoyé.",
      "Une étape de persona interrompue avant d’enregistrer sa réponse peut être refaite, et facturée de nouveau.",
      "Ses appels à un modèle peuvent être facturés.",
      "Tourne au plus 2 exécutions par jour.",
    ])
  })

  it("names the task that waits, its keys, and what no answer does", () => {
    show(proposal([
      { id: "a", task: { create: { assignee: "owner", title: "'Facture'", category: "maison", data: {}, waiting_for: { ref: "'42'", "de la part": "event.payload.supplier" } } } },
      { id: "b", ask: { context: "'OK ?'", options: ["oui"], on_answer: { oui: [] }, on_refused: [water] } },
    ]))
    expect(mayDo().slice(0, 2)).toEqual([
      "Crée une tâche « En attente » pour vous, reconnue par ref : 42, de la part : event.payload.supplier. Elle attend qu’un workflow la retrouve, ou que vous la terminiez.",
      "S’arrête pour vous demander de choisir : oui. Refuser ou laisser la carte expirer suit le chemin du refus.",
    ])
  })

  it("counts what a loop can do at most", () => {
    const pick = (id: string) => ({ id, decide: { question: "Urgent ?", arguments: {}, answers: { oui: [], unsure: [] } } })
    show(proposal([{ id: "each", loop: { over: "e.items", as: "item", max: 20, do: [pick("a"), pick("b")] } }]))
    expect(mayDo()).toContain("Recommence pour chaque élément : au plus 20 éléments, donc au plus 40 décisions.")
    expect(mayDo()).toContain("Ses appels à un modèle peuvent être facturés.")
  })

  it("gives a loop's maximum when nothing in its body is counted", () => {
    show(proposal([{ id: "each", loop: { over: "e.items", as: "item", max: 5, do: [{ id: "remember", seen: { mode: "add", set: "read", key: "item.id" } }] } }]))
    expect(mayDo()).toContain("Recommence pour chaque élément : au plus 5 éléments.")
  })

  it("names the rights it adds", () => {
    show(proposal([lookup], { rights_delta: { added: ["execute:budget", "mcp:banque/transactions", "native:read"], removed: [] } }))
    expect(open()).toContain("Ajoute : être lancé par Budget, banque/transactions, l’outil natif read")
  })

  it("writes out the characters that hide or reorder a sentence", () => {
    show(proposal([{ id: "b", ask: { context: "1", options: ["oui\u202enon"], on_answer: { "oui\u202enon": [] }, on_refused: [] } }], { does: "Vous\u200b demande." }))
    expect(article().textContent).not.toMatch(/[\u200b\u202e]/)
    expect(open()).toContain("Vous⟨U+200B⟩ demande.")
    expect(mayDo()[0]).toContain("oui⟨U+202E⟩non")
    expect(document.querySelector("[data-card-detail]")!.textContent).toContain("⟨U+202E⟩")
  })

  it("checks the proposed text as it is, not as it is drawn with its hidden characters written out", () => {
    // 500 characters, the limit: written out, the hidden one alone would push the contract past it.
    const callable = { description: `${"x".repeat(499)}\u202e`, input: { type: "object", properties: {} }, allow: ["shopper"] }
    const rights_delta = { added: ["execute:shopper"], removed: [] }
    show({ ...proposal([water], { rights_delta }, { callable }), request: { rights_delta } })
    expect(document.querySelector("[data-callable-check]")).toBeNull()
    expect(screen.getByRole("button", { name: /^Activer / })).toBeTruthy()
  })

  it.each([
    [{ event: "clock.once@1", at: "2026-12-30T08:00:00+01:00" }, "Si Bosco est arrêté à cette heure, il part une fois à son retour."],
    [{ event: "kanban.owner_done@1", task_id: "t", revision: 1 }, "Si la tâche change avant, ce départ est perdu."],
  ])("says in sight what can happen to the start %j", (subscription, words) => {
    show(proposal([water], {}, { subscribe: [subscription] }))
    expect(open()).toContain(words)
  })

  // Every kind of step, wherever it stands, is told without opening anything.
  const KINDS: [string, object, string][] = [
    ["an output", { output: { total: "1" } }, "Garde comme résultat : total."],
    ["a task", { task: { create: { assignee: "owner", title: "'x'", category: "c", data: {} } } }, " pour vous."],
    ["a task that waits", { task: { create: { assignee: "owner", title: "'x'", category: "c", data: {}, waiting_for: { ref: "'42'" } } } }, "reconnue par ref : 42"],
    ["an automatic task", { task: { create: { assignee: "persona:budget", title: "'x'", category: "c", data: {}, start: "auto" } } }, "Budget commencera sa tâche sans attendre votre accord"],
    ["a result on Telegram", { task: { create: { assignee: "owner", title: "'x'", category: "c", data: {}, send_result: "telegram" } } }, "Vous envoie le résultat sur Telegram."],
    ["an update", { task: { update: "a", state: "'done'" } }, "Fait avancer une tâche existante."],
    ["a search", { task: { find: { category: "'c'" } } }, "Cherche parmi vos tâches."],
    ["a routed search", { find_tasks: { category: "'c'", none: [], one: [], several: [] } }, "Cherche parmi vos tâches."],
    ["an MCP tool", { tool: { server: "s", name: "n", arguments: {}, result: { a: { type: "string" } } } }, "Appelle l’outil n du serveur s"],
    ["a native tool", { tool: { native: "read", arguments: { path: "'a'" }, text: { max_bytes: 9, too_long: "refuse" } } }, "Lit des fichiers du dossier de travail de Shopper."],
    ["a persona", { agent: { goal: "g", arguments: {}, tools: [], max_turns: 1, max_output_tokens: 64, timeout_s: 15 } }, "un seul tour, 64 jetons de réponse, 15 s"],
    ["a decision", { decide: { question: "q", arguments: {}, answers: { a: [], unsure: [] } } }, "Pose une question à un modèle"],
    ["a question", { ask: { context: "1", options: ["a"], on_answer: { a: [] }, on_refused: [] } }, "laisser la carte expirer"],
    ["a calculation", { transform: { program: "1", arguments: {}, result: { n: { type: "integer" } } } }, "Fait un calcul"],
    ["a memory", { seen: { set: "vus", key: "'a'", mode: "check" } }, "Se souvient de ce qu’il a déjà vu (vus)."],
    ["a call", { call: { workflow: "tri", arguments: {} } }, "Lance le workflow tri."],
    ["a wait", { schedule: { in_minutes: 1530 } }, "Attend 1 jour, 1 heure et 30 minutes avant de continuer."],
    ["a wait until a day", { schedule: { at: "'2026-12-22T09:00:00+01:00'" } }, "Attend jusqu’au 22 décembre 2026 à 09:00 avant de continuer."],
    ["a wait until a calculated day", { schedule: { at: "e.when" } }, "Attend jusqu’à une date connue à ce moment-là avant de continuer."],
  ]
  const PLACES: [string, (step: object) => object][] = [
    ["by itself", (step) => step],
    ["in a branch", (step) => ({ id: "p", if: "e.x", then: [], else: [step] })],
    ["in a decision", (step) => ({ id: "p", decide: { question: "q", arguments: {}, answers: { a: [step], unsure: [] } } })],
    ["in an answer", (step) => ({ id: "p", ask: { context: "1", options: ["a"], on_answer: { a: [step] }, on_refused: [] } })],
    ["in a refusal", (step) => ({ id: "p", ask: { context: "1", options: ["a"], on_answer: { a: [] }, on_refused: [step] } })],
    ["in a search", (step) => ({ id: "p", find_tasks: { category: "'c'", none: [], one: [], several: [step] } })],
    ["in a loop", (step) => ({ id: "p", loop: { over: "e.items", as: "item", max: 3, do: [step] } })],
  ]
  describe.each(KINDS)("tells %s", (_, step, words) => {
    it.each(PLACES)("%s", (_, place) => {
      show(proposal([place({ id: "k", ...step })]))
      expect(mayDo().join("\n")).toContain(words)
    })
    it("in a workflow a persona can start", () => {
      const callable = { description: "d", input: { type: "object", properties: {} }, allow: ["budget", "ops"], pin: ["ops"] }
      show(proposal([{ id: "k", ...step }], {}, { callable }))
      expect(mayDo().join("\n")).toContain(words)
      expect(mayDo()).toContain("Peut être lancé par Budget ou Ops ; Ops l’a comme outil direct.")
    })
  })

  it("keeps in sight what weighs on the decision", () => {
    const card = proposal([water], { retired: true, affected_readers: ["appelant"], base_version: 1,
      base_definition: JSON.stringify({ lang: 1, kind: "workflow", id: "jardin", persona: "shopper", subscribe: [], steps: [lookup], outputs: {} }),
      base_sentence: "Chaque lundi à 07:00 (Europe/Paris) : appelle l’outil transactions de banque.",
      rights_delta: { added: [], removed: ["mcp:banque/transactions"] },
      withdrawn_rights: [{ kind: "tool", target: "mcp:searxng/search", withdrawn_at: 1_766_000_000_000 }] })
    show({ ...card, urgent: true })
    const text = open()
    for (const words of ["Urgent", "Ce workflow est retiré : approuver cette version ne le remet pas en service.", "Retire : banque/transactions",
      "Vous aviez retiré ce droit", "Autres workflows affectés : appelant", "Réponse attendue avant",
      "Avant : Chaque lundi à 07:00 (Europe/Paris) : appelle l’outil transactions de banque."]) expect(text, words).toContain(words)
    expect(document.querySelector("[data-card-detail] > summary")!.textContent).toMatch(/^Le détail exact \(\d+ lignes ajoutées, \d+ retirées?\)$/)
  })

  it("says that a modification changes only the detail when its sentence is the same", () => {
    const card = proposal([water])
    show({ ...card, change: { ...card.change!, base_version: 1, base_definition: card.change!.definition, base_sentence: card.change!.sentence } })
    expect(open()).toContain("Dit en une phrase, rien ne change : les différences sont dans le détail exact.")
  })

  it.each([
    ["a tool it cannot read", [{ id: "x", tool: { server: "s", name: "n" } }], "Droits non vérifiés"],
    ["a persona step it cannot read", [{ id: "x", agent: { goal: 3 } }], "Étape persona illisible"],
    ["a question it cannot read", [{ id: "x", ask: {} }], "Étape « demander » illisible"],
    ["a calculation it cannot read", [{ id: "x", transform: {} }], "Transformation N1 illisible"],
    ["a decision it cannot read", [{ id: "x", decide: {} }], "Décision illisible"],
    ["a memory it cannot read", [{ id: "x", seen: {} }], "Mémoire entre exécutions illisible"],
  ])("keeps in sight that the page cannot read %s, and offers no approval", (_, steps, words) => {
    show(proposal(steps))
    expect(open()).toContain(words)
    expect(screen.queryByRole("button", { name: /^Activer/ })).toBeNull()
  })

  it("never opens with raw data, even for a card it cannot read", () => {
    const { change: _, ...bare } = proposal([water])
    show({ ...bare, request: { target: { kind: "workflow", id: "jardin" } } })
    expect(open()).toContain("Cette page ne sait pas lire cette carte")
    expect(open()).not.toContain("{")
    expect(article().textContent).toContain('"jardin"')
  })
})
