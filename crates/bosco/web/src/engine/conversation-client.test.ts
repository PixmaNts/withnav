// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest"
import { HttpError } from "@withnav/chat"
import { discoverModels } from "./admin-api"
import { permissionReasonFr } from "./chat-words"
import { answerSecret, boscoSessionClient, getDefinition, listPersonas, personaTools } from "./conversation-client"
import { disconnected } from "./api"

/**
 * The Conversation tab's transport: the paired cookie only. Every request is recorded with its method, path, headers
 * and body, one test per route, to prove what the page sends.
 */
type Call = { method: string; path: string; headers: Record<string, string>; body: string | null; credentials?: RequestCredentials }
let calls: Call[] = []

function serve(reply: () => Response) {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const headers: Record<string, string> = {}
    new Headers(init?.headers).forEach((v, k) => { headers[k] = v })
    calls.push({ method: init?.method ?? "GET", path: String(input), headers, body: typeof init?.body === "string" ? init.body : null, credentials: init?.credentials })
    return reply()
  }))
}
const json = (body: unknown, status = 200) => () => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } })
const empty = () => new Response(null, { status: 204 })
afterEach(() => vi.unstubAllGlobals())

const signedOut = vi.fn()
disconnected.subscribe(signedOut)
const client = boscoSessionClient("bosco")
const last = () => calls[calls.length - 1]!

/** What every request of the tab holds: the cookie, never a bearer; the CSRF header exactly on what makes the host act. */
function expectCookieOnly(c: Call, mutation: boolean) {
  expect(c.credentials).toBe("same-origin")
  expect(c.headers.authorization).toBeUndefined()
  expect(c.headers["x-bosco-request"]).toBe(mutation ? "1" : undefined)
  expect(c.path.startsWith("/api/v1/")).toBe(true)
}

it("sends the header with the reads that make the host act, which it refuses without", async () => {
  serve(json({}))
  await getDefinition("bosco")
  await discoverModels("mock").catch(() => {})
  expect(calls.map((c) => c.path)).toEqual(["/api/v1/personas/bosco/definition", "/api/v1/admin/providers/mock/models"])
  for (const call of calls) {
    expect(call.method).toBe("GET")
    expectCookieOnly(call, true)
  }
})

describe("the cookie client's routes", () => {
  it("lists the conversations", async () => {
    serve(json({ sessions: [{ id: "c1" }] }))
    expect(await client.list()).toEqual([{ id: "c1" }])
    expect([last().method, last().path, last().body]).toEqual(["GET", "/api/v1/personas/bosco/conversations", null])
    expectCookieOnly(last(), false)
  })

  it("reads the model catalogue", async () => {
    serve(json({ models: [], default_agent: "bosco" }))
    expect(await client.models()).toEqual({ models: [], default_agent: "bosco" })
    expect([last().method, last().path]).toEqual(["GET", "/api/v1/personas/bosco/models"])
    expectCookieOnly(last(), false)
  })

  it("creates with the model and variant only, never an agent", async () => {
    serve(json({ session_id: "c2", actor_state: "idle" }))
    await client.create({ agent: "bosco", model: "mock/m", variant: null })
    expect([last().method, last().path, JSON.parse(last().body!)]).toEqual(["POST", "/api/v1/personas/bosco/conversations", { model: "mock/m", variant: null }])
    expect(last().headers["content-type"]).toBe("application/json")
    expectCookieOnly(last(), true)
  })

  it("resumes by id on the same route", async () => {
    serve(json({ session_id: "c2", actor_state: "idle" }))
    await client.resume("c2")
    expect([last().method, last().path, JSON.parse(last().body!)]).toEqual(["POST", "/api/v1/personas/bosco/conversations", { resume: "c2" }])
    expectCookieOnly(last(), true)
  })

  it("reads and deletes one conversation", async () => {
    serve(json({ session_id: "c/1" }))
    await client.summary("c/1")
    expect([last().method, last().path]).toEqual(["GET", "/api/v1/personas/bosco/conversations/c%2F1"])
    expectCookieOnly(last(), false)
    serve(empty)
    await client.remove("c1")
    expect([last().method, last().path, last().body]).toEqual(["DELETE", "/api/v1/personas/bosco/conversations/c1", null])
    expectCookieOnly(last(), true)
  })

  it("sends text and one skill without a target actor", async () => {
    serve(json({ accepted: true, actor_state: "running" }))
    await client.send("c1", [{ type: "text", text: "hi" }, { type: "skill", name: "demo" }])
    expect([last().method, last().path]).toEqual(["POST", "/api/v1/personas/bosco/conversations/c1/messages"])
    expect(JSON.parse(last().body!)).toEqual({ mode: "next-turn", content: [{ type: "text", text: "hi" }, { type: "skill", name: "demo" }] })
    expect(last().body).not.toContain("target_actor_id")
    expectCookieOnly(last(), true)
  })

  it("answers or ignores a choice on the question route", async () => {
    serve(json({ accepted: true }))
    await client.answerQuestion("c1", { question_call_id: "q1", selected: [0] })
    expect([last().path, JSON.parse(last().body!)]).toEqual(["/api/v1/personas/bosco/conversations/c1/questions/q1", { kind: "choice", selected: [0] }])
    await client.ignoreQuestion!("c1", "q1")
    expect([last().path, JSON.parse(last().body!)]).toEqual(["/api/v1/personas/bosco/conversations/c1/questions/q1", { kind: "ignore" }])
    expectCookieOnly(last(), true)
  })

  it("stops without a body", async () => {
    serve(json({ accepted: true, actor_state: "stopped" }))
    await client.stop("c1")
    expect([last().method, last().path, last().body]).toEqual(["POST", "/api/v1/personas/bosco/conversations/c1/stop", null])
    expectCookieOnly(last(), true)
  })

  it("selects a model, a variant, or no variant", async () => {
    serve(json({ operation_id: "o", ok: true }))
    await client.selectModel("c1", "mock/other")
    expect([last().path, JSON.parse(last().body!)]).toEqual(["/api/v1/personas/bosco/conversations/c1/model", { model: "mock/other" }])
    await client.selectVariant("c1", "high")
    expect(JSON.parse(last().body!)).toEqual({ variant: "high" })
    await client.selectVariant("c1", null)
    expect(JSON.parse(last().body!)).toEqual({ variant: null })
    expectCookieOnly(last(), true)
  })

  it("answers a permission bound to the call and turn shown", async () => {
    serve(json({ accepted: true, held: true }))
    expect(await client.answerPermission("c1", "r1", "hold", undefined, { callDigest: "d", turnId: "t" })).toEqual({ accepted: true, held: true })
    expect([last().path, JSON.parse(last().body!)]).toEqual(["/api/v1/personas/bosco/conversations/c1/questions/r1", { kind: "permission", decision: "hold", call_digest: "d", turn_id: "t" }])
    expectCookieOnly(last(), true)
  })

  it("reads skills and the context estimate", async () => {
    serve(json({ skills: [] }))
    await client.skills("c1")
    expect([last().method, last().path]).toEqual(["GET", "/api/v1/personas/bosco/conversations/c1/skills"])
    await client.context("c1")
    expect(last().path).toBe("/api/v1/personas/bosco/conversations/c1/context")
    expectCookieOnly(last(), false)
  })

  it("opens the event stream with the last seq as Last-Event-ID", async () => {
    serve(() => new Response("", { status: 200, headers: { "content-type": "text/event-stream" } }))
    await client.events("c1", 41, new AbortController().signal)
    expect([last().method, last().path, last().headers["last-event-id"], last().headers.accept]).toEqual(["GET", "/api/v1/personas/bosco/conversations/c1/events", "41", "text/event-stream"])
    expectCookieOnly(last(), false)
    await client.events("c1", null, new AbortController().signal)
    expect(last().headers["last-event-id"]).toBeUndefined()
  })

  it("scopes the routes and the query keys by persona, escaping its id", async () => {
    const shopper = boscoSessionClient("shopper")
    expect([client.scope, shopper.scope]).toEqual(["bosco:bosco", "bosco:shopper"])
    serve(json({ sessions: [] }))
    await shopper.list()
    expect(last().path).toBe("/api/v1/personas/shopper/conversations")
    await boscoSessionClient("a/b").summary("s1")
    expect(last().path).toBe("/api/v1/personas/a%2Fb/conversations/s1")
  })

  it("lists the personas and reads one persona's granted tools, read-only", async () => {
    serve(json({ personas: [{ id: "bosco" }, { id: "shopper" }] }))
    expect(await listPersonas()).toEqual([{ id: "bosco" }, { id: "shopper" }])
    expect([last().method, last().path, last().body]).toEqual(["GET", "/api/v1/personas", null])
    expectCookieOnly(last(), false)
    const tools = { persona: "shopper", root: "/home/o/.bosco/shopper", tools: [{ name: "mcp__searxng__searxng_web_search", kind: "mcp", server: "searxng", tool: "searxng_web_search", server_state: "ready" }] }
    serve(json(tools))
    expect(await personaTools("shopper")).toEqual(tools)
    expect([last().method, last().path, last().body]).toEqual(["GET", "/api/v1/personas/shopper/tools", null])
    expectCookieOnly(last(), false)
    await personaTools("shopper", "s/1")
    expect([last().method, last().path, last().body]).toEqual(["GET", "/api/v1/personas/shopper/tools?conversation=s%2F1", null])
  })

  it("offers neither nav's agents nor its bypass", () => {
    expect([client.agents, client.bypass]).toEqual([undefined, false])
  })
})

describe("the cookie client's refusals", () => {
  it("turns a problem's code into the error reason, with its message", async () => {
    serve(json({ status: 409, title: "Conflict", code: "resume_required", errors: [{ code: "resume_required", path: "", message: "the conversation is stopped" }] }, 409))
    const error = await client.send("c1", [{ type: "text", text: "x" }]).catch((e) => e)
    expect(error).toBeInstanceOf(HttpError)
    expect([error.status, error.reason, error.message]).toEqual([409, "resume_required", "the conversation is stopped"])
  })

  it("signs out on 401", async () => {
    signedOut.mockClear()
    serve(json({ status: 401, title: "Unauthorized", code: "unauthenticated", errors: [] }, 401))
    const error = await client.list().catch((e) => e)
    expect(error).toBeInstanceOf(HttpError)
    expect(error.status).toBe(401)
    expect(signedOut).toHaveBeenCalledTimes(1)
  })

  it("keeps the words of a refusal the host itself answers 503", async () => {
    serve(() => new Response(JSON.stringify({ code: "conversations_unavailable", title: "No conversations" }), { status: 503, headers: { "content-type": "application/problem+json" } }))
    const error = await client.stop("c1").then(() => null, (e: unknown) => e) as HttpError
    expect([error.status, error.reason, error.message]).toEqual([503, "conversations_unavailable", "No conversations"])
  })

  it.each([
    ["a cut connection", async () => { throw new TypeError("network") }, 0],
    ["a gateway error", async () => new Response("<html>Bad Gateway</html>", { status: 502 }), 502],
  ])("says after %s that a change may be done, and of a message that it may have left", async (_, answer, status) => {
    vi.stubGlobal("fetch", vi.fn(answer))
    const stop = await client.stop("c1").then(() => null, (e: unknown) => e) as HttpError
    expect([stop instanceof HttpError, stop.status]).toEqual([true, status])
    expect(stop.message).toContain("c’est peut-être déjà fait")
    const send = await client.send("c1", [{ type: "text", text: "x" }]).catch((e) => e)
    expect(send.status).toBe(status)
    expect(send.message).toContain("votre message est peut-être parti")
    expect((await client.list().catch((e) => e)).message).not.toContain("peut-être")
  })

  it("says of a message accepted with a reply cut on the way that it may have left", async () => {
    serve(() => new Response(new ReadableStream({ start: (body) => body.error(new TypeError("cut")) }), { status: 202 }))
    const error = await client.send("c1", [{ type: "text", text: "x" }]).then(() => null, (e: unknown) => e) as HttpError
    expect(error.message).toContain("votre message est peut-être parti")
  })

  it("says a change may be done when a gateway error is itself cut on the way", async () => {
    serve(() => new Response(new ReadableStream({ start: (body) => body.error(new TypeError("cut")) }), { status: 502 }))
    const error = await client.stop("c1").then(() => null, (e: unknown) => e) as HttpError
    expect([error.status, error.message.includes("c’est peut-être déjà fait")]).toEqual([502, true])
  })

  it("says of a success whose words are cut short that the change may be done", async () => {
    serve(() => new Response('{"accepted":tr', { status: 202, headers: { "content-type": "application/json" } }))
    const stop = await client.stop("c1").then(() => null, (e: unknown) => e) as HttpError
    expect(stop?.message).toContain("c’est peut-être déjà fait")
    const send = await client.send("c1", [{ type: "text", text: "x" }]).then(() => null, (e: unknown) => e) as HttpError
    expect(send?.message).toContain("votre message est peut-être parti")
  })

  it("reports an unreachable server as status 0", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => { throw new TypeError("network") }))
    const error = await client.list().catch((e) => e)
    expect([error instanceof HttpError, error.status]).toEqual([true, 0])
  })
})

describe("the event stream", () => {
  const card = (tool: string) => ({ seq: 4, kind: "permission.requested", payload: { request_id: `r-${tool}`, tool, always_label: `Always (global): ${tool} *` } })
  const chunked = (text: string, at: number[]) => {
    const bytes = new TextEncoder().encode(text)
    const cuts = [0, ...at, bytes.length]
    return new ReadableStream<Uint8Array>({
      start(controller) {
        for (let i = 0; i + 1 < cuts.length; i++) controller.enqueue(bytes.slice(cuts[i], cuts[i + 1]))
        controller.close()
      },
    })
  }

  it("shows a card's Always as the server sent it and leaves every other frame as it was", async () => {
    const frames = [
      `id: 3\ndata: ${JSON.stringify({ seq: 3, kind: "turn.start", payload: { turn_id: "t" } })}\n\n`,
      `id: 4\ndata: ${JSON.stringify(card("task_create"))}\n\n`,
      `id: 5\ndata: ${JSON.stringify({ ...card("tasks_read"), seq: 5 })}\n\n`,
    ].join("")
    // Cut inside the frames' lines, the card's data line among them.
    serve(() => new Response(chunked(frames, [40, 90, 133]), { status: 200, headers: { "content-type": "text/event-stream" } }))
    const response = await client.events("c1", 2, new AbortController().signal)
    expect(last().path).toBe("/api/v1/personas/bosco/conversations/c1/events")
    expect(last().headers["last-event-id"]).toBe("2")
    const text = await response.text()
    const data = text.split("\n").filter((l) => l.startsWith("data: ")).map((l) => JSON.parse(l.slice(6)))
    expect(data.map((e) => e.kind)).toEqual(["turn.start", "permission.requested", "permission.requested"])
    expect(data[1].payload).toEqual({ request_id: "r-task_create", tool: "task_create", always_label: "Toujours autoriser" })
    expect(data[2].payload.always_label).toBe("Toujours autoriser")
    expect(text).not.toContain("Always")
  })

  it("shows a card without Always when the server sent none", async () => {
    const bare = { seq: 4, kind: "permission.requested", payload: { request_id: "r-workflow_propose", tool: "workflow_propose" } }
    const frames = `id: 4\ndata: ${JSON.stringify(bare)}\n\n`
    serve(() => new Response(frames, { status: 200, headers: { "content-type": "text/event-stream" } }))
    const text = await (await client.events("c1", null, new AbortController().signal)).text()
    const data = JSON.parse(text.split("\n").find((l) => l.startsWith("data: "))!.slice(6))
    expect(data.payload).toEqual({ request_id: "r-workflow_propose", tool: "workflow_propose" })
  })

  it.each(["reminder_create", "reminder_cancel", "bash", "fetch", "workflow_run_note"])("keeps the Always the server sent on %s, as on reminders_read", async (tool) => {
    const frames = [card(tool), { ...card("reminders_read"), seq: 5 }].map((e) => `id: ${e.seq}\ndata: ${JSON.stringify(e)}\n\n`).join("")
    serve(() => new Response(frames, { status: 200, headers: { "content-type": "text/event-stream" } }))
    const text = await (await client.events("c1", null, new AbortController().signal)).text()
    const data = text.split("\n").filter((l) => l.startsWith("data: ")).map((l) => JSON.parse(l.slice(6)))
    expect(data[0].payload).toEqual({ request_id: `r-${tool}`, tool, always_label: "Toujours autoriser" })
    expect(data[1].payload.always_label).toBe("Toujours autoriser")
  })

  it("shows a file write's card as the server sent it: Always only where the server offered it", async () => {
    const offered = { ...card("write"), seq: 4 }
    const once = { seq: 5, kind: "permission.requested", payload: { request_id: "r-edit", tool: "edit" } }
    const frames = [offered, once].map((e) => `id: ${e.seq}\ndata: ${JSON.stringify(e)}\n\n`).join("")
    serve(() => new Response(frames, { status: 200, headers: { "content-type": "text/event-stream" } }))
    const text = await (await client.events("c1", null, new AbortController().signal)).text()
    const data = text.split("\n").filter((l) => l.startsWith("data: ")).map((l) => JSON.parse(l.slice(6)))
    expect(data.map((e) => "always_label" in e.payload)).toEqual([true, false])
    expect(data[0].payload.always_label).toBe("Toujours autoriser")
  })

  it("says an MCP tool as the owner reads it, keeps the rule Always would store, and shows one tools event", async () => {
    const mcp = { ...card("mcp__searxng__searxng_web_search"), seq: 4 }
    const narrow = { seq: 5, kind: "permission.requested", payload: { request_id: "r-w", tool: "write", always_label: "Always (project): write notes/**" } }
    const bridge = { seq: 6, kind: "command.result", payload: { name: "mcp_tools", ok: true, data: { removed: ["mcp__a__y"] } } }
    const frames = [mcp, narrow, bridge].map((e) => `id: ${e.seq}\ndata: ${JSON.stringify(e)}\n\n`).join("")
    serve(() => new Response(frames, { status: 200, headers: { "content-type": "text/event-stream" } }))
    const text = await (await client.events("c1", null, new AbortController().signal)).text()
    const data = text.split("\n").filter((l) => l.startsWith("data: ")).map((l) => JSON.parse(l.slice(6)))
    expect(data[0].payload).toMatchObject({ tool: "searxng_web_search (searxng)", always_label: "Toujours autoriser cet outil, partout" })
    expect(data[1].payload.always_label).toBe("Toujours autoriser : write notes/**")
    expect(data[2].payload.name).toBe("tools_changed")
  })

  it("says in French what is at risk, and what Always would let through", async () => {
    const asked = (seq: number, reason: string, always_label?: string) =>
      ({ seq, kind: "permission.requested", payload: { request_id: `r-${seq}`, tool: "bash", reason, always_label } })
    const frames = [
      asked(1, "this call is dangerous: deletion, services (scores: requested 0.1)", "Always (global): danger deletion; danger services"),
      asked(2, "this call is dangerous: deletion"),
      asked(3, "a permission rule asks for this call"),
    ].map((e) => `id: ${e.seq}\ndata: ${JSON.stringify(e)}\n\n`).join("")
    serve(() => new Response(frames, { status: 200, headers: { "content-type": "text/event-stream" } }))
    const text = await (await client.events("c1", null, new AbortController().signal)).text()
    const data = text.split("\n").filter((l) => l.startsWith("data: ")).map((l) => JSON.parse(l.slice(6)).payload)
    expect(data[0].always_label).toBe("Toujours autoriser : suppression, services et processus (arrêt et redémarrage de la machine compris)")
    expect(permissionReasonFr(data[0].reason)).toBe("Action à risque : suppression, services et processus (arrêt et redémarrage de la machine compris). « Toujours » autorisera sans redemander toute action de ce genre, pour tous les personas, tâches comprises.")
    // No button, no word about it.
    expect(permissionReasonFr(data[1].reason)).toBe("Action à risque : suppression.")
    expect(permissionReasonFr(data[2].reason)).toBe("Une de vos règles demande votre accord pour cet appel.")
    expect(permissionReasonFr("this call is dangerous: mcp__searxng__search")).toBe("Action à risque : l’outil search (searxng), qui peut modifier quelque chose.")
  })

  it("says on an MCP tool's card how far Always reaches", async () => {
    const frame = { seq: 1, kind: "permission.requested", payload: { request_id: "r", tool: "mcp__mail__send", reason: "this call is dangerous: mcp__mail__send", always_label: "Always (global): mcp__mail__send *" } }
    serve(() => new Response(`id: 1\ndata: ${JSON.stringify(frame)}\n\n`, { status: 200, headers: { "content-type": "text/event-stream" } }))
    const text = await (await client.events("c1", null, new AbortController().signal)).text()
    const { payload } = JSON.parse(text.split("\n").find((l) => l.startsWith("data: "))!.slice(6))
    expect(payload.always_label).toBe("Toujours autoriser cet outil, partout")
    expect(permissionReasonFr(payload.reason)).toBe("Action à risque : l’outil send (mail), qui peut modifier quelque chose. « Toujours » autorisera sans redemander tous les appels de cet outil, par tous les personas, dans les conversations, les tâches et les workflows.")
  })

  it("passes a refused stream through untouched", async () => {
    serve(json({ code: "not_found" }, 404))
    const response = await client.events("c1", null, new AbortController().signal)
    expect(response.status).toBe(404)
    expect(await response.json()).toEqual({ code: "not_found" })
  })
})

it("has Aujourd’hui read what waits again once a conversation's question is answered", async () => {
  serve(json({ accepted: true }))
  const told = vi.fn()
  window.addEventListener("bosco:proposal-answered", told)
  await client.answerQuestion("c1", { question_call_id: "q1", selected: [0] })
  await client.ignoreQuestion!("c1", "q1")
  await client.answerPermission("c1", "r1", "allow_once")
  await answerSecret("bosco", "c1", "q2", null)
  expect(told).toHaveBeenCalledTimes(4)
})
