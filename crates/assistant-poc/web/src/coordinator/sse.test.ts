import { describe, expect, it } from "vitest"
import { SseParser } from "./sse"

const feedAll = (chunks: string[]) => { const p = new SseParser(); return { p, out: chunks.flatMap((c) => p.feed(c)) } }

describe("SSE parser", () => {
  it("joins an event split anywhere, including inside a CRLF", () => {
    const { out } = feedAll(["id: 4\nda", "ta: {\"a\"", ":1}\r", "\n\r", "\n"])
    expect(out).toEqual([{ event: "message", data: "{\"a\":1}", id: "4" }])
  })

  it("accepts LF, CRLF and lone CR line ends, one character at a time", () => {
    const text = "id: 1\ndata: a\n\nid: 2\r\ndata: b\r\n\r\nid: 3\rdata: c\r\r"
    const { out } = feedAll([...text])
    expect(out.map((m) => [m.id, m.data])).toEqual([["1", "a"], ["2", "b"], ["3", "c"]])
  })

  it("joins data lines with newlines, skips comments, drops a BOM, keeps the event name", () => {
    const { out } = feedAll(["\uFEFF: keep-alive\n", "event: resync\ndata:first\ndata:  second\n\n"])
    expect(out).toEqual([{ event: "resync", data: "first\n second", id: null }])
  })

  it("dispatches nothing without data, never inherits an id, reads retry", () => {
    const { p, out } = feedAll(["id: 9\n\n", "retry: 2500\n", "data: x\n\n", "retry: soon\n\n"])
    expect(out).toEqual([{ event: "message", data: "x", id: null }])
    expect(p.retry).toBe(2500)
  })

  it("keeps an unfinished event until its blank line arrives", () => {
    const p = new SseParser()
    expect(p.feed("id: 5\ndata: {\"type\":\"turn.st")).toEqual([])
    expect(p.feed("art\"}\n")).toEqual([])
    expect(p.feed("\n")).toEqual([{ event: "message", data: "{\"type\":\"turn.start\"}", id: "5" }])
  })
})
