import { afterEach, describe, expect, it, vi } from "vitest"
import { ask, EngineError } from "./api"

const reply = (status: number, body: string, type = "application/json") => () =>
  Promise.resolve(new Response(status === 204 ? null : body, { status, headers: { "content-type": type } }))
const lost = () => Promise.reject(new TypeError("Failed to fetch"))

async function failure(method: "GET" | "POST", answer: () => Promise<Response>): Promise<EngineError> {
  vi.stubGlobal("fetch", answer)
  return ask(method, "/api/v1/thing").then(() => { throw new Error("answered") }, (error: EngineError) => error)
}

afterEach(() => vi.unstubAllGlobals())

describe("ask", () => {
  it.each([
    ["no reply", lost],
    ["a success nobody can read", reply(200, "<html>proxy</html>", "text/html")],
    ["a success that says nothing", reply(202, "null")],
    ["a gateway's error", reply(502, "Bad Gateway", "text/plain")],
    ["a gateway's error with a code of its own", reply(502, JSON.stringify({ code: "bad_gateway" }))],
  ])("says a change may have been made after %s, never a read", async (_, answer) => {
    expect((await failure("POST", answer)).unknown).toBe(true)
    expect((await failure("GET", answer)).unknown).toBe(false)
  })

  it("keeps the host's refusal: its code, each field it names, and nothing done", async () => {
    const error = await failure("POST", reply(503, JSON.stringify({ code: "vault_locked", errors: [{ code: "locked", path: "/a", message: "no" }] }), "application/problem+json"))
    expect(error).toMatchObject({ status: 503, code: "vault_locked", unknown: false, fields: [{ code: "locked", path: "/a", message: "no" }] })
  })

  it("answers null for no content", async () => {
    vi.stubGlobal("fetch", reply(204, ""))
    await expect(ask("DELETE", "/api/v1/thing")).resolves.toBeNull()
  })
})
