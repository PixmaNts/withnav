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

type Options = { model?: string; tools?: string[]; outside?: boolean; search?: (q: string) => Response }
function host({ model = "mock/sees", tools = ["read"], outside = false, search }: Options = {}) {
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
    if (url.pathname === "/api/v1/personas") return reply(200, { personas: [{ id: "coordinator" }, { id: "shopper" }] })
    if (url.pathname === "/api/v1/conversations/search") return search?.(url.searchParams.get("q")!) ?? reply(200, { results: [], truncated: null, unreadable: [] })
    const at = url.pathname.match(/^\/api\/v1\/personas\/(\w+)\/(.+)$/)
    if (!at) return reply(200, { items: [], watermark: 0 })
    const [, persona, rest] = at
    const row = { id: "c1", title: "Photo", created_at: "2026-12-11T08:00:00Z", updated_at: "2026-12-11T08:01:00Z", message_count: 1, agent: persona, model: selected, variant: null, live: true, read_only: false, resume_disabled_reason: null }
    if (rest === "tools") return reply(200, { persona, root: "/home/o/Documents", tools: tools.map((name) => ({ name, kind: "native" })), conversation: null })
    if (rest === "definition") return reply(200, { model: { effective: model }, mcp: { servers: [] } })
    if (rest === "models") return reply(200, { default_agent: persona, models: [["mock/sees", true], ["mock/blind", false], ["mock/unknown", undefined]].map(([name, images]) => ({ name, images, gateway: "mock", provider_group: "mock", upstream_id: name, api: "chat", supports_tools: true, context_window: 128000 })) })
    if (rest === "conversations") return method === "POST" ? reply(200, { session_id: "c1", actor_state: "idle" }) : reply(200, { sessions: [row] })
    if (rest === "conversations/c1/events") return new Response(EVENTS, { status: 200, headers: { "content-type": "text/event-stream" } })
    if (rest === "conversations/c1/messages") return reply(200, { accepted: true, actor_state: "running" })
    if (rest === "conversations/c1/model") { selected = JSON.parse(String(init?.body)).model; return reply(200, { operation_id: "o", ok: true }) }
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

describe("images in a persona's conversation", () => {
  it("previews an image, uploads its bytes with the owner's headers, and sends it by id", async () => {
    host()
    await open("conversation/coordinator/c1")
    for (const name of ["Joindre des images", "Prendre une photo", "Joindre des fichiers"]) expect(chat().getByRole("button", { name })).toBeTruthy()
    await drop([PNG()])
    expect(chat().getByRole("list", { name: "Pièces jointes à envoyer" }).querySelector("img")).toBeTruthy()
    expect(chat().getByRole("button", { name: "Retirer photo é.png" })).toBeTruthy()
    await send()
    const [upload] = posts("/attachments")
    expect(upload.path).toBe("/api/v1/personas/coordinator/conversations/c1/attachments?name=photo%20%C3%A9.png")
    expect([upload.headers["x-assistant-request"], upload.headers.authorization, upload.headers["content-type"]]).toEqual(["1", undefined, "application/octet-stream"])
    expect(upload.body).toBeInstanceOf(File)
    expect(JSON.parse(String(posts("/messages")[0].body)).content).toEqual([{ type: "image", attachment_id: "up1" }])
  })

  it.each([["mock/blind", "mock/blind"], ["mock/unknown", "mock/unknown"]])("says %s does not declare images before anything is sent, and leads to the model choice", async (model) => {
    host({ model })
    await open("conversation/coordinator/c1")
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
    await open("conversation/coordinator")
    await drop([PNG()])
    expect(chat().getByRole("alert").textContent).toContain("mock/blind")
    cleanup()
    host({ model: "mock/sees" })
    await open("conversation/coordinator")
    await drop([PNG()])
    expect(chat().queryByRole("alert")).toBeNull()
    expect(sendButton().disabled).toBe(false)
  })

  it("shows an image of the history from the conversation's own route, and opens it full size", async () => {
    host()
    await open("conversation/coordinator/c1")
    const thumb = await chat().findByRole("button", { name: /chat\.png/ })
    await waitFor(() => expect(thumb.querySelector("img")).toBeTruthy())
    expect(calls.some((c) => c.path === "/api/v1/personas/coordinator/conversations/c1/attachments/img1")).toBe(true)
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
    await open("conversation/coordinator/c1")
    await drop([PDF()])
    fireEvent.change(chat().getByRole("textbox"), { target: { value: "Relis ce bail" } })
    await send()
    expect(posts("/files").map((c) => c.path)).toEqual(["/api/v1/personas/coordinator/conversations/c1/files?name=bail.pdf"])
    expect(JSON.parse(String(posts("/messages")[0].body)).content).toEqual([{ type: "text", text: "Relis ce bail\n\nFichier joint : `pieces-jointes/2026-12-22/bail.pdf`" }])
  })

  it("says before sending that the persona cannot read files, with the way to its rights", async () => {
    host({ tools: ["skill"] })
    await open("conversation/coordinator/c1")
    await drop([PDF()])
    const notice = chat().getByRole("alert")
    expect(notice.textContent).toContain("n’a pas le droit de lire des fichiers")
    expect(within(notice).getByRole("link").getAttribute("href")).toBe("#personas/coordinator/outils")
    expect(sendButton().disabled).toBe(true)
    fireEvent.click(chat().getByRole("button", { name: "Retirer bail.pdf" }))
    expect(chat().queryByRole("alert")).toBeNull()
  })

  it("asks before writing in a folder outside the assistant's, and sends nothing when the owner declines", async () => {
    host({ outside: true })
    await open("conversation/coordinator/c1")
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

describe("the search in the conversation list", () => {
  const found = (over: object) => ({ persona: "shopper", conversation: "c1", title: "Lampe", at: "2026-12-10T08:00:00Z", author: "owner", seq: 1, excerpt: { before: "une ", match: "LAMPE", after: " <b>rouge</b>" }, ...over })
  const type = async (q: string) => {
    fireEvent.change(screen.getByRole("searchbox", { name: "Rechercher dans vos conversations" }), { target: { value: q } })
    await act(async () => { await new Promise((r) => setTimeout(r, 350)) })
  }

  it("shows the persona, title, date and words found, and opens the conversation at that message", async () => {
    host({ search: () => reply(200, { results: [found({}), found({ persona: "coordinator", conversation: "c1", title: null, author: "persona", seq: 3, turn_id: "t1" })], truncated: null, unreadable: [] }) })
    await open("conversation/coordinator/c1")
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
    expect(second.getAttribute("href")).toBe("#conversation/coordinator/c1?message=turn%3At1")
    await act(async () => { location.hash = second.getAttribute("href")!; window.dispatchEvent(new HashChangeEvent("hashchange")) })
    await settle()
    expect(shadow().querySelector("[data-found]")!.textContent).toContain("Un chat gris")
  })

  it("keeps the search when a result opens another persona's conversation", async () => {
    host({ search: () => reply(200, { results: [found({})], truncated: null, unreadable: [] }) })
    await open("conversation/coordinator/c1")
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
    await open("conversation/coordinator/c1")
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
    expect(screen.getByRole("list", { name: "Conversations avec Coordinateur" })).toBeTruthy()
  })
})
