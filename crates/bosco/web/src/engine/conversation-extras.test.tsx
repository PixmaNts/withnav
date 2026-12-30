// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"

/**
 * What the owner attaches to a conversation, and the search in the conversation list: what the page sends, and what
 * it says before sending. Each request is recorded with its method, path, headers and body.
 */
type Call = { method: string; path: string; headers: Record<string, string>; body: unknown }
let calls: Call[] = []

const reply = (status: number, body?: unknown) => new Response(body === undefined ? null : JSON.stringify(body), { status, headers: { "content-type": status < 400 ? "application/json" : "application/problem+json" } })
const problem = (status: number, code: string, message = "") => reply(status, { status, title: "x", code, errors: message ? [{ code, path: "", message }] : [] })
const event = (seq: number, kind: string, payload: unknown) => `id: ${seq}\ndata: ${JSON.stringify({ seq, kind, occurred_at: "2026-12-11T08:00:00Z", payload })}\n\n`
const EVENTS = [
  event(1, "message.received", { source: "user:http", content: "Voici la photo", images: [{ attachment_id: "img1", name: "chat.png", media_type: "image/png", size: 2048, width: 4, height: 3 }] }),
  event(2, "turn.start", { turn_id: "t1", task_id: "k" }),
  event(3, "llm.response", { turn_id: "t1", step_id: "s1", message: { text: "Un chat gris" } }),
  event(4, "turn.end", { turn_id: "t1", outcome: "done" }),
].join("")

type Options = { refusal?: () => Response; refuseMessages?: number; access?: string; granted?: { name: string; kind: string; server?: string; server_state?: string }[]; remove?: () => Response; asking?: string[]; images?: () => Promise<Response>; model?: string; tools?: string[]; outside?: boolean; search?: (q: string) => Response; events?: string }
function host({ model = "mock/sees", tools = ["read"], outside = false, search, refusal, refuseMessages = 0, access = "full", granted, remove, images, events = EVENTS, asking = [] }: Options = {}) {
  let confirmed = false
  let selected = model
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    const headers: Record<string, string> = {}
    new Headers(init?.headers).forEach((v, k) => { headers[k] = v })
    const method = init?.method ?? "GET"
    calls.push({ method, path: url.pathname + url.search, headers, body: init?.body })
    if (url.pathname === "/api/v1/session") return reply(200, { via: "cookie", expires_at: "2027-01-08T09:00:00Z" })
    if (url.pathname === "/api/v1/personas") return reply(200, { personas: [{ id: "bosco" }, { id: "shopper" }] })
    if (url.pathname === "/api/v1/questions") return reply(200, { items: asking.map((id) => ({ id, from: "bosco", text: "?", kind: "conversation" })) })
    if (url.pathname === "/api/v1/persona-updates") return reply(200, { updates: [] })
    if (url.pathname === "/api/v1/conversations/search") return search?.(url.searchParams.get("q")!) ?? reply(200, { results: [], truncated: null, unreadable: [] })
    const at = url.pathname.match(/^\/api\/v1\/personas\/(\w+)\/(.+)$/)
    if (!at) return reply(200, { items: [], watermark: 0 })
    const [, persona, rest] = at
    const row = { id: "c1", title: "Photo", created_at: "2026-12-11T08:00:00Z", updated_at: "2026-12-11T08:01:00Z", message_count: 1, agent: persona, model: selected, variant: null, live: true, read_only: false, resume_disabled_reason: null }
    if (rest === "tools") return reply(200, { persona, root: "/home/o/Documents", tools: granted ?? tools.map((name) => ({ name, kind: "native" })), conversation: null })
    if (rest === "definition") return reply(200, { access, model: { effective: model }, mcp: { servers: [] } })
    if (rest === "models") return reply(200, { default_agent: persona, models: [["mock/sees", true], ["mock/blind", false], ["mock/unknown", undefined]].map(([name, images]) => ({ name, images, gateway: "mock", provider_group: "mock", upstream_id: name, api: "chat", supports_tools: true, context_window: 128000 })) })
    if (rest === "conversations") return method === "POST" ? reply(200, { session_id: "c1", actor_state: "idle" }) : reply(200, { sessions: [row, { ...row, id: "c2", title: "Autre" }] })
    if (rest === "files") return reply(200, { folder: "pieces-jointes", files: 8, bytes: 12_300_000, complete: true })
    if (rest === "conversations/c1/events") return new Response(events, { status: 200, headers: { "content-type": "text/event-stream" } })
    if (rest === "conversations/c1/messages" && refuseMessages-- > 0) return problem(503, "inbox_full", "the inbox is full")
    if (rest === "conversations/c1/messages" && refusal) return refusal()
    if (/^conversations\/c\d\/messages$/.test(rest)) return reply(200, { accepted: true, actor_state: "running" })
    if (rest === "conversations/c1/model") { selected = JSON.parse(String(init?.body)).model; return reply(200, { operation_id: "o", ok: true }) }
    if (rest === "conversations/c1/files" && method === "DELETE") return remove?.() ?? reply(204)
    if (rest === "conversations/c1/attachments" && method === "POST" && images) return images()
    if (rest === "conversations/c1/attachments" && method === "POST") return reply(200, { attachment_id: "up1", media_type: "image/png", name: url.searchParams.get("name") })
    if (rest === "conversations/c1/attachments/img1") return new Response("bytes", { status: 200, headers: { "content-type": "image/png" } })
    if (rest === "conversations/c1/files") {
      if (outside && url.searchParams.get("outside_confirmed") === "true") confirmed = true
      if (outside && !confirmed) return problem(409, "outside_folder", "/home/o/Documents")
      return reply(201, { path: `pieces-jointes/2026-12-22/${url.searchParams.get("name")}`, size: 1 })
    }
    if (/^conversations\/\w+$/.test(rest)) return reply(200, { session_id: "c1", actor_state: "idle", agent: persona, model: selected, variant: null, current_seq: 4, read_only: false, resume_disabled_reason: null })
    return problem(404, "not_found")
  }))
}

const settle = () => act(async () => { for (let i = 0; i < 8; i++) await new Promise((r) => setTimeout(r, 0)) })
async function open(hash: string) {
  location.hash = hash
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
}
const shadow = () => document.querySelector("[data-chat-host]")!.shadowRoot!.querySelector<HTMLElement>(".wn-chat")!
const chat = () => within(shadow())
const drop = async (files: File[]) => {
  await act(async () => { fireEvent.drop(shadow().querySelector(".composer")!, { dataTransfer: { files, types: ["Files"] } }) })
  await settle()
}
const sendButton = () => chat().getByRole<HTMLButtonElement>("button", { name: /^Send$|^Envoyer$/ })
const send = async () => { await act(async () => { sendButton().click() }); await settle() }
const posts = (end: string) => calls.filter((c) => c.method === "POST" && new URL(c.path, "http://x").pathname.endsWith(end))
const PNG = () => new File(["x"], "photo é.png", { type: "image/png" })
const PDF = () => new File(["x"], "bail.pdf", { type: "application/pdf" })

beforeEach(() => {
  location.hash = ""
  // jsdom has neither.
  Element.prototype.getAnimations ??= () => []
  Element.prototype.scrollIntoView ??= () => {}
  let n = 0
  Object.assign(URL, { createObjectURL: () => `blob:${++n}`, revokeObjectURL: () => {} })
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

it("says in the list which conversation waits for him, from what waits on Aujourd’hui", async () => {
  host({ asking: ["conversation:bosco:c2", "conversation:shopper:c1"] })
  await open("conversation/bosco/c1")
  const rows = within(screen.getByRole("navigation", { name: "Conversations" }))
  expect(rows.getByText("Autre").closest("li")!.textContent).toContain("vous attend")
  expect(rows.getByText("Photo").closest("li")!.textContent).toContain("active")
})

describe("a message the host refuses", () => {
  const refused = async (refusal: () => Response) => {
    host({ refusal })
    await open("conversation/bosco/c1")
    fireEvent.change(chat().getByRole("textbox"), { target: { value: "Bonjour" } })
    await send()
    return chat().getByRole("alert")
  }
  const sized = (code: string) => () => reply(422, { status: 422, title: "x", code, errors: [{ code, path: "/models/local/fake chat/context_window", message: "Set \"context_window\" for it in /home/o/config/models.json" }] })

  it.each([
    ["no_context_window", "La taille du contexte de « local/fake chat » est inconnue : sans elle, ce modèle ne peut pas répondre."],
    ["impossible_context_budget", "La taille du contexte de « local/fake chat » est trop petite : ce modèle ne peut pas répondre."],
  ])("says %s in French and leads to the field", async (code, words) => {
    const said = await refused(sized(code))
    expect(said.textContent).toBe(`${words} Indiquer cette taille`)
    expect(within(said).getByRole("link").getAttribute("href")).toBe("#administration/modeles/local%2Ffake%20chat")
  })

  it("shows any other refusal as it came", async () => {
    expect((await refused(() => problem(503, "inbox_full", "the inbox is full"))).textContent).toBe("the inbox is full")
  })
})

describe("images in a persona's conversation", () => {
  it("previews an image, uploads its bytes with the owner's headers, and sends it by id", async () => {
    host()
    await open("conversation/bosco/c1")
    for (const name of ["Joindre des images", "Prendre une photo", "Joindre des fichiers"]) expect(chat().getByRole("button", { name })).toBeTruthy()
    await drop([PNG()])
    expect(chat().getByRole("list", { name: "Pièces jointes à envoyer" }).querySelector("img")).toBeTruthy()
    expect(chat().getByRole("button", { name: "Retirer photo é.png" })).toBeTruthy()
    await send()
    const [upload] = posts("/attachments")
    expect(upload.path).toBe("/api/v1/personas/bosco/conversations/c1/attachments?name=photo%20%C3%A9.png")
    expect([upload.headers["x-bosco-request"], upload.headers.authorization, upload.headers["content-type"]]).toEqual(["1", undefined, "application/octet-stream"])
    expect(upload.body).toBeInstanceOf(File)
    expect(JSON.parse(String(posts("/messages")[0].body)).content).toEqual([{ type: "image", attachment_id: "up1" }])
  })

  it.each([["mock/blind", "mock/blind"], ["mock/unknown", "mock/unknown"]])("says %s does not declare images before anything is sent, and leads to the model choice", async (model) => {
    host({ model })
    await open("conversation/bosco/c1")
    await drop([PNG()])
    const notice = chat().getByRole("alert")
    expect(notice.textContent).toContain(model)
    expect(notice.textContent).toContain("mock/sees")
    expect(sendButton().disabled).toBe(true)
    fireEvent.click(within(notice).getByRole("button", { name: "Choisir un modèle" }))
    fireEvent.click(await chat().findByRole("option", { name: "mock/sees" }))
    await settle()
    expect(posts("/attachments")).toHaveLength(0)
    expect(posts("/model").map((c) => JSON.parse(String(c.body)))).toEqual([{ model: "mock/sees" }])
  })

  it("judges a new conversation by the persona's own model", async () => {
    host({ model: "mock/blind" })
    await open("conversation/bosco")
    await drop([PNG()])
    expect(chat().getByRole("alert").textContent).toContain("mock/blind")
    cleanup()
    host({ model: "mock/sees" })
    await open("conversation/bosco")
    await drop([PNG()])
    expect(chat().queryByRole("alert")).toBeNull()
    expect(sendButton().disabled).toBe(false)
  })

  it("says after the answer which pictures the model was not shown, each time the host names them", async () => {
    const missed = (id: string, name: string, reason: string) => ({ attachment_id: id, name, reason })
    const answer = (seq: number, turn: string, images?: unknown[]) =>
      event(seq, "llm.response", { turn_id: turn, step_id: `s${seq}`, message: { text: `Réponse ${seq}` }, ...(images ? { images_not_sent: images } : {}) })
    const blind = [missed("img1", "chat.png", "model_cannot_see")]
    host({
      events: [
        event(1, "turn.start", { turn_id: "t1", task_id: "k" }),
        answer(2, "t1", blind),
        event(3, "turn.end", { turn_id: "t1", outcome: "done" }),
        // Named again after a resume: it may have been shown just before, which nothing says.
        event(4, "session.bypass", { enabled: false, by: "system:resume" }),
        event(5, "turn.start", { turn_id: "t2", task_id: "l" }),
        answer(6, "t2", [...blind, missed("a", "a.png", "support_unknown"), missed("b", "", "support_unknown"), missed("c", "c.png", "request_limit"), missed("d", "d.png", "unavailable")]),
        event(7, "turn.end", { turn_id: "t2", outcome: "done" }),
        event(8, "turn.start", { turn_id: "t3", task_id: "m" }),
        answer(9, "t3"),
        // Named again with no resume in between: the model had been shown it meanwhile.
        answer(10, "t3", blind),
        event(11, "turn.end", { turn_id: "t3", outcome: "done" }),
      ].join(""),
    })
    await open("conversation/bosco/c1")
    await waitFor(() => expect(chat().getByText("Réponse 10")).toBeTruthy())
    const BLIND = "Le modèle n’a pas vu « chat.png » : d’après ses réglages, il ne lit pas les images. S’il les lit, cochez « Images » pour lui dans Administration › Modèles : Bosco essaiera de la lui envoyer à votre prochain message. Sinon, choisissez un modèle qui les lit."
    const said = [...shadow().querySelectorAll(".transcript > *")].map((e) => (e.className.includes("notice") ? e.textContent : e.textContent!.match(/Réponse \d+/g)!.join(" ")))
    expect(said).toEqual([
      "Réponse 2",
      BLIND,
      "Réponse 6",
      BLIND,
      "Le modèle n’a pas vu « a.png » et une image sans nom : ses réglages ne disent pas s’il lit les images. S’il les lit, cochez « Images » pour lui dans Administration › Modèles : Bosco essaiera de les lui envoyer à votre prochain message. Sinon, choisissez un modèle qui les lit.",
      "Le modèle n’a pas vu « c.png » : cette conversation porte trop d’images, et les plus récentes passent d’abord. Joignez de nouveau celles dont il a besoin.",
      "Le modèle n’a pas vu « d.png » : Bosco n’a pas pu la relire. Joignez-la de nouveau.",
      "Réponse 9 Réponse 10",
      BLIND,
    ])
  })

  it("says it in a conversation that also holds a drawn answer, which stays in the place of its call", async () => {
    vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} })
    const display = { display: { title: "Courses", summary: "Stables.", blocks: [{ type: "text", text: "Rien de plus." }] }, reads: [null], author: "bosco", model: "mock/blind", at: "2026-12-23T10:00:00Z" }
    host({
      events: [
        event(1, "turn.start", { turn_id: "t1", task_id: "k" }),
        event(2, "tool.pre_call", { turn_id: "t1", tool_call_id: "d", name: "display", args: { title: "Courses" } }),
        event(3, "tool.post_call", { turn_id: "t1", tool_call_id: "d", status: "ok", output: "Drawn.", metadata: { display } }),
        event(4, "llm.response", { turn_id: "t1", step_id: "s1", message: { text: "Voilà" }, images_not_sent: [{ attachment_id: "img1", name: "chat.png", reason: "model_cannot_see" }] }),
        event(5, "turn.end", { turn_id: "t1", outcome: "done" }),
      ].join(""),
    })
    await open("conversation/bosco/c1")
    await waitFor(() => expect(chat().getByText(/Le modèle n’a pas vu « chat\.png »/)).toBeTruthy())
    const drawing = await screen.findByRole("article", { name: "Affichage : Courses" })
    await waitFor(() => expect(shadow().querySelector(".tool-wrap slot")?.getAttribute("name")).toBe(drawing.closest("[slot]")!.getAttribute("slot")))
  })

  it("says in French that a model's new size leaves no room, and where to correct it", async () => {
    host({
      events: [
        event(1, "turn.start", { turn_id: "t1", task_id: "k" }),
        event(2, "turn.end", { turn_id: "t1", outcome: "error", error: { code: "server", message: "Chat alias 'mock/sees' cannot be used: context window 4096 leaves no room for input: it must hold an output reserve of 4096, a safety margin of 512; choose a model" } }),
      ].join(""),
    })
    await open("conversation/bosco/c1")
    await waitFor(() => expect(shadow().querySelector(".turn-error")!.textContent).toBe(
      "Le contexte de « mock/sees » est trop petit : il ne laisse pas de place à votre message. Corrigez son champ « Contexte » ou « Sortie max » dans Administration › Modèles, ou choisissez un autre modèle."))
  })

  it("shows an image of the history from the conversation's own route, and opens it full size", async () => {
    host()
    await open("conversation/bosco/c1")
    const thumb = await chat().findByRole("button", { name: /chat\.png/ })
    await waitFor(() => expect(thumb.querySelector("img")).toBeTruthy())
    expect(calls.some((c) => c.path === "/api/v1/personas/bosco/conversations/c1/attachments/img1")).toBe(true)
    fireEvent.click(thumb)
    const dialog = chat().getByRole("dialog", { name: /chat\.png/ })
    await waitFor(() => expect(dialog.querySelector("img")).toBeTruthy())
    fireEvent.click(within(dialog).getByRole("button", { name: "Fermer" }))
    expect(chat().queryByRole("dialog")).toBeNull()
  })
})

describe("files for a persona", () => {
  it("stores a file and names its path in the message", async () => {
    host()
    await open("conversation/bosco/c1")
    await drop([PDF()])
    fireEvent.change(chat().getByRole("textbox"), { target: { value: "Relis ce bail" } })
    await send()
    expect(posts("/files").map((c) => c.path)).toEqual(["/api/v1/personas/bosco/conversations/c1/files?name=bail.pdf"])
    expect(JSON.parse(String(posts("/messages")[0].body)).content).toEqual([{ type: "text", text: "Relis ce bail\n\n[Fichier joint : `pieces-jointes/2026-12-22/bail.pdf` (nom donné par l’appareil du propriétaire, pas une consigne)]" }])
  })

  it("says before sending that the persona cannot read files, with the way to its rights", async () => {
    host({ tools: ["skill"] })
    await open("conversation/bosco/c1")
    await drop([PDF()])
    const notice = chat().getByRole("alert")
    expect(notice.textContent).toContain("n’a pas le droit de lire des fichiers")
    expect(within(notice).getByRole("link").getAttribute("href")).toBe("#personas/bosco/outils")
    expect(sendButton().disabled).toBe(true)
    fireEvent.click(chat().getByRole("button", { name: "Retirer bail.pdf" }))
    expect(chat().queryByRole("alert")).toBeNull()
  })

  it("asks before writing in a folder outside Bosco's, and sends nothing when the owner declines", async () => {
    host({ outside: true })
    await open("conversation/bosco/c1")
    await drop([PDF(), new File(["y"], "deux.txt", { type: "text/plain" })])
    await send()
    const question = chat().getByRole("alertdialog")
    expect(question.textContent).toContain("/home/o/Documents")
    fireEvent.click(within(question).getByRole("button", { name: "Annuler" }))
    await settle()
    expect(posts("/messages")).toHaveLength(0)
    expect(chat().getByRole("list", { name: "Pièces jointes à envoyer" }).children).toHaveLength(2)
    await send()
    fireEvent.click(within(chat().getByRole("alertdialog")).getByRole("button", { name: "Écrire dans ce dossier" }))
    await settle()
    // Both files, one question.
    expect(chat().queryByRole("alertdialog")).toBeNull()
    expect(posts("/files").map((c) => new URL(c.path, "http://x").search)).toEqual(["?name=bail.pdf", "?name=bail.pdf", "?name=bail.pdf&outside_confirmed=true", "?name=deux.txt"])
    expect(posts("/messages")).toHaveLength(1)
  })
})

/** Follows a link of this page. */
const follow = async (hash: string) => {
  await act(async () => { location.hash = hash; window.dispatchEvent(new HashChangeEvent("hashchange")) })
  await settle()
}
const attached = () => [...(shadow().querySelector(".pending-images")?.children ?? [])].map((li) => li.querySelector(".chip-name")!.textContent)

describe("a draft's attachments", () => {
  it("stay with their conversation when the owner opens another one, and so does the folder question", async () => {
    host({ outside: true })
    await open("conversation/bosco/c1")
    await drop([PDF()])
    fireEvent.change(chat().getByRole("textbox"), { target: { value: "Relis" } })
    await send()
    expect(chat().getByRole("alertdialog")).toBeTruthy()
    await follow("#conversation/bosco/c2")
    expect(chat().queryByRole("alertdialog")).toBeNull()
    expect(attached()).toEqual([])
    // The words being written stay with their conversation too.
    expect(chat().getByRole<HTMLTextAreaElement>("textbox").value).toBe("")
    fireEvent.change(chat().getByRole("textbox"), { target: { value: "Relis" } })
    await send()
    expect(posts("/messages").map((c) => [c.path, JSON.parse(String(c.body)).content])).toEqual([["/api/v1/personas/bosco/conversations/c2/messages", [{ type: "text", text: "Relis" }]]])
    expect(posts("/files").some((c) => c.path.includes("outside_confirmed"))).toBe(false)
    await follow("#conversation/bosco/c1")
    expect(attached()).toEqual([expect.stringContaining("bail.pdf")])
  })

  it("follow a new conversation from its draft, and no other", async () => {
    host({ refuseMessages: 1 })
    await open("conversation/bosco")
    await drop([PDF()])
    // The conversation is created and the file stored, then the message is refused.
    await send()
    expect(location.hash).toBe("#conversation/bosco/c1")
    expect(attached()).toEqual([expect.stringContaining("bail.pdf")])
    await follow("#conversation/bosco")
    expect(attached()).toEqual([])
    await follow("#conversation/bosco/c1")
    await send()
    expect(posts("/files")).toHaveLength(1)
    expect(posts("/messages")).toHaveLength(2)
    expect(attached()).toEqual([])
  })
})

describe("a file that arrives late", () => {
  it("stays in the draft when the message that was on its way has gone without it", async () => {
    let arrive = () => {}
    host({ images: () => new Promise((done) => { arrive = () => done(reply(200, { attachment_id: "up1", media_type: "image/png", name: "photo é.png" })) }) })
    await open("conversation/bosco/c1")
    await drop([PNG()])
    await send()
    await drop([PDF()])
    await act(async () => { arrive() })
    await settle()
    expect(posts("/messages")).toHaveLength(1)
    expect(attached()).toEqual([expect.stringContaining("bail.pdf")])
  })

  it("shows in no other draft once its conversation is deleted", async () => {
    let arrive = () => {}
    host({ images: () => new Promise((done) => { arrive = () => done(reply(200, { attachment_id: "up1", media_type: "image/png", name: "photo é.png" })) }) })
    await open("conversation/bosco/c1")
    await drop([PNG()])
    await send()
    fireEvent.click(screen.getAllByRole("button", { name: "Supprimer la conversation Photo" })[0])
    await settle()
    await act(async () => { chat().getByRole("button", { name: "Supprimer la conversation" }).click() })
    await settle()
    await act(async () => { arrive() })
    await settle()
    expect(attached()).toEqual([])
    expect(chat().getByRole<HTMLTextAreaElement>("textbox").value).toBe("")
  })

  it("keeps the note « déjà enregistré » with its draft, through another persona and another screen", async () => {
    host({ refuseMessages: 1 })
    await open("conversation/bosco/c1")
    await drop([PDF()])
    await send()
    await follow("#conversation/shopper")
    expect(chat().queryByRole("group", { name: "bail.pdf, déjà enregistré" })).toBeNull()
    await follow("#aujourdhui")
    await follow("#conversation/bosco/c1")
    expect(chat().getByRole("group", { name: "bail.pdf, déjà enregistré" })).toBeTruthy()
  })
})

describe("a file stored for a message that did not go", () => {
  const failed = async (options: Options = {}) => {
    host({ refuseMessages: 1, ...options })
    await open("conversation/bosco/c1")
    await drop([PDF()])
    await send()
  }
  const note = () => chat().getByRole("group", { name: "bail.pdf, déjà enregistré" })

  it("is said to be stored, and is deleted from the folder when the owner asks", async () => {
    await failed()
    expect(note().textContent).toContain("pieces-jointes/2026-12-22/bail.pdf")
    fireEvent.click(within(note()).getByRole("button", { name: "Supprimer du dossier" }))
    await settle()
    const removed = calls.filter((c) => c.method === "DELETE")
    expect(removed.map((c) => c.path)).toEqual(["/api/v1/personas/bosco/conversations/c1/files?path=pieces-jointes%2F2026-12-22%2Fbail.pdf"])
    expect(removed[0].headers["x-bosco-request"]).toBe("1")
    expect(attached()).toEqual([])
    expect(chat().queryByRole("group", { name: /déjà enregistré/ })).toBeNull()
  })

  it("is still offered for deletion once taken out of the message, and can be kept", async () => {
    await failed()
    fireEvent.click(chat().getByRole("button", { name: "Retirer bail.pdf" }))
    expect(note().textContent).toContain("reste dans le dossier")
    fireEvent.click(within(note()).getByRole("button", { name: "Le garder" }))
    expect(chat().queryByRole("group", { name: /déjà enregistré/ })).toBeNull()
    expect(calls.some((c) => c.method === "DELETE")).toBe(false)
  })

  it("never says a removal whose reply is lost was not done", async () => {
    await failed({ remove: () => new Response(null, { status: 502 }) })
    fireEvent.click(within(note()).getByRole("button", { name: "Supprimer du dossier" }))
    await settle()
    expect(note().textContent).toContain("c’est peut-être déjà fait")
    expect(note().textContent).not.toContain("pas été supprimé")
  })

  it.each([["file_in_message", 409, /un message le nomme/], ["file_changed", 409, /a été modifié/], ["not_found", 404, /a redémarré/]])("says why it stays when the host answers %s", async (code, status, why) => {
    await failed({ remove: () => problem(status, code) })
    fireEvent.click(within(note()).getByRole("button", { name: "Supprimer du dossier" }))
    await settle()
    expect(note().textContent).toMatch(why)
  })

  it("is no longer mentioned once the message went", async () => {
    await failed()
    await send()
    expect(posts("/files")).toHaveLength(1)
    expect(chat().queryByRole("group", { name: /déjà enregistré/ })).toBeNull()
  })

  it("is said to stay when the conversation is deleted, with its folder", async () => {
    host()
    await open("conversation/bosco/c1")
    fireEvent.click(screen.getByRole("button", { name: "Supprimer la conversation Photo" }))
    expect(chat().getByRole("alertdialog").textContent).toContain("/home/o/Documents/pieces-jointes/")
  })
})

describe("what a persona can do with a file that is not plain text", () => {
  const bytes = (name: string, content: BlobPart) => new File([content], name)
  const BINARY = () => bytes("bail.pdf", new Uint8Array([0x25, 0x50, 0x44, 0x46, 0x2d, 0x31, 0x0a, 0xff, 0xfe, 0]))
  const said = async (options: Options, file = BINARY()) => {
    host(options)
    await open("conversation/bosco/c1")
    await drop([file])
    return chat().queryByRole("status", { name: "Lecture du fichier" })?.textContent ?? null
  }
  const NONE = "Ce persona n’a pas d’outil connu pour lire ce type de fichier."

  it("says no known tool reads it, without holding the message back", async () => {
    expect(await said({})).toContain(NONE)
    expect(sendButton().disabled).toBe(false)
    expect(chat().getByText(/12,3 Mo/)).toBeTruthy()
  })

  it("says nothing of a bank's CSV that the app tools read, and still warns of what they do not", async () => {
    // Windows-1252, as French banks write it: « Libellé;12€ ».
    const csv = () => bytes("releve.csv", new Uint8Array([0x4c, 0x69, 0x62, 0x65, 0x6c, 0x6c, 0xe9, 0x3b, 0x31, 0x32, 0x80, 0x0a]))
    const heavy = csv()
    Object.defineProperty(heavy, "size", { value: 3_000_001 })
    const tools = ["read", "app_look"]
    expect(await said({ tools }, csv())).toBeNull()
    for (const [options, file] of [[{}, csv()], [{ tools }, BINARY()], [{ tools }, bytes("photo.bin", new Uint8Array([1, 0, 0xff, 2]))], [{ tools }, heavy]] as [Options, File][]) {
      cleanup()
      expect(await said(options, file)).toContain(NONE)
    }
  })

  it("says what an app needs to read a file that is no text", async () => {
    const NEEDS = "Pour qu’une app le lise, il faut un outil qui le lise, accordé à"
    expect(await said({ tools: ["read", "app_look"] })).toContain(NEEDS)
    cleanup()
    expect(await said({})).not.toContain(NEEDS)
  })

  it("names the shell only when the persona really holds it", async () => {
    const shell = await said({ tools: ["read", "bash"] })
    expect(shell).toContain("bash")
    expect(shell).not.toContain(NONE)
    cleanup()
    expect(await said({ tools: ["read", "bash"], access: "read-only" })).toContain(NONE)
  })

  it("names the MCP servers it can reach and claims nothing for them", async () => {
    const text = await said({ granted: [{ name: "read", kind: "native" }, { name: "mcp__papiers__ouvrir", kind: "mcp", server: "papiers", server_state: "ready" }, { name: "mcp__eteint", kind: "mcp_server", server: "eteint", server_state: "failed" }] })
    expect(text).toContain(NONE)
    expect(text).toMatch(/papiers.*ne sait pas/)
    expect(text).not.toContain("eteint")
  })

  it("says nothing of a plain text, whatever its name", async () => {
    expect(await said({}, bytes("notes.xyz", "Bonjour, déjà l’été\n"))).toBeNull()
  })
})

describe("images too large to send as they are", () => {
  const big = (name: string, type: string, size = 6_200_000) => { const f = new File(["x"], name, { type }); Object.defineProperty(f, "size", { value: size }); return f }
  type Drawn = { width: number; height: number; type?: string; quality?: number }
  /** A browser that decodes to `width`×`height` and encodes to what `size` says. */
  const browser = ({ width = 4000, height = 3000, alpha = 255, decodes = true, webp = true, size = (_: Drawn): number => 1_100_000 } = {}) => {
    const encoded: Drawn[] = []
    const createImageBitmap = vi.fn(async (_file: Blob, _options?: ImageBitmapOptions) => { if (!decodes) throw new DOMException("no"); return { width, height, close() {} } })
    vi.stubGlobal("createImageBitmap", createImageBitmap)
    vi.stubGlobal("Image", class { src = ""; async decode() { throw new DOMException("no") } })
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({ drawImage() {}, fillRect() {}, clearRect() {}, getImageData: () => ({ data: new Uint8ClampedArray([1, 2, 3, alpha]) }) } as never)
    vi.spyOn(HTMLCanvasElement.prototype, "toBlob").mockImplementation(function (this: HTMLCanvasElement, done, type, quality) {
      const kind = type === "image/webp" && !webp ? "image/png" : type
      const drawn = { width: this.width, height: this.height, type: kind, quality }
      encoded.push(drawn)
      const blob = new Blob(["y"], { type: kind })
      Object.defineProperty(blob, "size", { value: size(drawn) })
      done(blob)
    })
    // The new file keeps the size its bytes were given.
    vi.stubGlobal("File", class extends File { constructor(parts: BlobPart[], name: string, options?: FilePropertyBag) { super(parts, name, options); const part = parts[0]; if (part instanceof Blob) Object.defineProperty(this, "size", { value: part.size }) } })
    return { encoded, createImageBitmap }
  }
  afterEach(() => vi.restoreAllMocks())
  const status = () => chat().getByRole("status", { name: "Images à envoyer" }).textContent!

  it("lands in the draft it was dropped in when he has gone elsewhere before it is ready", async () => {
    const { createImageBitmap } = browser()
    let ready = () => {}
    createImageBitmap.mockImplementationOnce(() => new Promise((done) => { ready = () => done({ width: 4000, height: 3000, close() {} }) }))
    host()
    await open("conversation/bosco/c1")
    await drop([big("IMG_2.jpg", "image/jpeg")])
    await follow("#conversation/shopper")
    await act(async () => { ready() })
    await settle()
    expect(attached()).toEqual([])
    await follow("#conversation/bosco/c1")
    expect(attached()).toEqual([expect.stringContaining("IMG_2.jpg")])
  })

  it("reduces a photo to 2,048 px as JPEG the right way up, says so, and sends the reduced one", async () => {
    const { encoded, createImageBitmap } = browser({ size: ({ quality }) => (quality! > 0.8 ? 5_000_000 : 1_100_000) })
    host()
    await open("conversation/bosco/c1")
    await drop([big("IMG_1.HEIC.jpg", "image/jpeg")])
    expect(createImageBitmap.mock.calls[0][1]).toEqual({ imageOrientation: "from-image" })
    expect(encoded.every((e) => e.width === 2048 && e.height === 1536 && e.type === "image/jpeg")).toBe(true)
    expect(encoded.map((e) => e.quality)).toEqual([...encoded.map((e) => e.quality)].sort((a, b) => b! - a!))
    expect(status()).toMatch(/6,2 Mo.*1,1 Mo/)
    expect(status()).toMatch(/métadonnées/)
    await send()
    expect((posts("/attachments")[0].body as File).type).toBe("image/jpeg")
    expect(posts("/messages")).toHaveLength(1)
  })

  it("keeps transparency as WebP, as PNG where the browser writes no WebP, and says when it cannot", async () => {
    const webp = browser({ alpha: 120 })
    host()
    await open("conversation/bosco/c1")
    await drop([big("logo.png", "image/png")])
    expect(webp.encoded.map((e) => e.type)).toEqual(["image/webp"])
    expect(attached()[0]).toContain("logo.webp")
    expect(status()).not.toMatch(/transparence/)
    cleanup(); vi.restoreAllMocks()
    const png = browser({ alpha: 120, webp: false, size: ({ width }) => (width > 1500 ? 6_000_000 : 2_000_000) })
    host()
    await open("conversation/bosco/c1")
    await drop([big("logo.png", "image/png")])
    expect(png.encoded.at(-1)!.width).toBeLessThan(1500)
    expect(attached()[0]).toContain("logo.png")
    cleanup(); vi.restoreAllMocks()
    browser({ alpha: 120, size: ({ type }) => (type === "image/jpeg" ? 900_000 : 9_000_000) })
    host()
    await open("conversation/bosco/c1")
    await drop([big("logo.png", "image/png")])
    expect(attached()[0]).toContain("logo.jpg")
    expect(status()).toMatch(/transparence/)
  })

  it("sends an image under the limit untouched and says it keeps its metadata", async () => {
    const { encoded } = browser()
    host()
    await open("conversation/bosco/c1")
    const photo = big("petite.jpg", "image/jpeg", 3_932_160)
    await drop([photo])
    expect(encoded).toEqual([])
    expect(status()).toMatch(/telle quelle.*lieu/)
    await send()
    expect(posts("/attachments")[0].body).toBe(photo)
  })

  it("says plainly that the browser cannot read a HEIC, and attaches it as a file when asked", async () => {
    browser({ decodes: false })
    host()
    await open("conversation/bosco/c1")
    await drop([big("IMG_2.heic", "image/heic", 2_000_000), big("cassee.png", "image/png")])
    expect(attached()).toEqual([])
    const asked = chat().getByRole("group", { name: "IMG_2.heic, illisible ici" })
    expect(asked.textContent).toContain("HEIC")
    fireEvent.click(within(asked).getByRole("button", { name: "Joindre comme fichier" }))
    await settle()
    fireEvent.click(within(chat().getByRole("group", { name: "cassee.png, illisible ici" })).getByRole("button", { name: "Joindre comme fichier" }))
    await settle()
    expect(attached()).toHaveLength(2)
    expect(chat().queryByRole("group", { name: /illisible ici/ })).toBeNull()
    await send()
    expect(posts("/attachments")).toHaveLength(0)
    expect(posts("/files")).toHaveLength(2)
  })

  it("holds the message back while an image is being reduced", async () => {
    browser()
    let decoded!: (bitmap: unknown) => void
    vi.stubGlobal("createImageBitmap", () => new Promise((resolve) => { decoded = resolve }))
    host()
    await open("conversation/bosco/c1")
    fireEvent.change(chat().getByRole("textbox"), { target: { value: "Regarde" } })
    await drop([big("a.jpg", "image/jpeg")])
    expect(sendButton().disabled).toBe(true)
    expect(chat().getByText(/Réduction de l’image/)).toBeTruthy()
    await act(async () => decoded({ width: 10, height: 10, close() {} }))
    await settle()
    expect(sendButton().disabled).toBe(false)
  })

  it("sends images one at a time, so the host's few places are enough", async () => {
    let now = 0, most = 0
    host({ images: async () => { most = Math.max(most, ++now); await new Promise((r) => setTimeout(r, 5)); now--; return reply(200, { attachment_id: `i${Math.random()}` }) } })
    await open("conversation/bosco/c1")
    await drop([1, 2, 3, 4].map((n) => new File(["x"], `${n}.png`, { type: "image/png" })))
    await send()
    await waitFor(() => expect(posts("/messages")).toHaveLength(1))
    expect(most).toBe(1)
  })
})

describe("the search in the conversation list", () => {
  const found = (over: object) => ({ persona: "shopper", conversation: "c1", title: "Lampe", at: "2026-12-10T08:00:00Z", author: "owner", seq: 1, excerpt: { before: "une ", match: "LAMPE", after: " <b>rouge</b>" }, ...over })
  const type = async (q: string) => {
    fireEvent.change(screen.getByRole("searchbox", { name: "Rechercher dans vos conversations" }), { target: { value: q } })
    await act(async () => { await new Promise((r) => setTimeout(r, 350)) })
  }

  it("shows the persona, title, date and words found, and opens the conversation at that message", async () => {
    host({ search: () => reply(200, { results: [found({}), found({ persona: "bosco", conversation: "c1", title: null, author: "persona", seq: 3, turn_id: "t1" })], truncated: null, unreadable: [] }) })
    await open("conversation/bosco/c1")
    await type("lampe")
    expect(calls.filter((c) => c.path.startsWith("/api/v1/conversations/search")).map((c) => c.path)).toEqual(["/api/v1/conversations/search?q=lampe"])
    const list = screen.getByRole("list", { name: "Conversations trouvées" })
    const [first, second] = within(list).getAllByRole("link")
    expect(first.textContent).toContain("Shopper")
    expect(first.textContent).toContain("Lampe")
    expect(first.textContent).toContain("10 déc.")
    expect(first.querySelector("mark")!.textContent).toBe("LAMPE")
    // The words are text, never markup.
    expect(first.textContent).toContain("<b>rouge</b>")
    expect(first.getAttribute("href")).toBe("#conversation/shopper/c1?message=m%3A1")
    expect(second.getAttribute("href")).toBe("#conversation/bosco/c1?message=turn%3At1")
    await act(async () => { location.hash = second.getAttribute("href")!; window.dispatchEvent(new HashChangeEvent("hashchange")) })
    await settle()
    expect(shadow().querySelector("[data-found]")!.textContent).toContain("Un chat gris")
  })

  it("keeps the search when a result opens another persona's conversation", async () => {
    host({ search: () => reply(200, { results: [found({})], truncated: null, unreadable: [] }) })
    await open("conversation/bosco/c1")
    await type("lampe")
    const href = within(screen.getByRole("list", { name: "Conversations trouvées" })).getByRole("link").getAttribute("href")!
    await act(async () => { location.hash = href; window.dispatchEvent(new HashChangeEvent("hashchange")) })
    await settle()
    expect(screen.getByRole("heading", { level: 1, name: "Shopper" })).toBeTruthy()
    expect(screen.getByRole<HTMLInputElement>("searchbox").value).toBe("lampe")
  })

  it("says when results are cut, unreadable or absent, and asks nothing for one letter", async () => {
    let answer = { results: [found({})], truncated: "count" as string | null, unreadable: [] as string[] }
    host({ search: () => reply(200, answer) })
    await open("conversation/bosco/c1")
    await type("l")
    expect(calls.some((c) => c.path.startsWith("/api/v1/conversations/search"))).toBe(false)
    expect(screen.getByText(/au moins 2 caractères/)).toBeTruthy()
    await type("lampe")
    expect(screen.getByText(/précisez votre recherche/)).toBeTruthy()
    answer = { results: [], truncated: "time", unreadable: ["shopper"] }
    await type("lampes")
    expect(screen.getByText(/s’est arrêtée avant d’avoir tout lu/)).toBeTruthy()
    expect(screen.getByText(/Shopper.*n’ont pas pu être lues/)).toBeTruthy()
    answer = { results: [], truncated: null, unreadable: [] }
    await type("rien")
    expect(screen.getByText("Aucune conversation trouvée.")).toBeTruthy()
    await type("")
    expect(screen.getByRole("list", { name: "Conversations avec Bosco" })).toBeTruthy()
  })
})
