/**
 * Server-Sent Events over fetch. The browser's EventSource can't send a Last-Event-ID on its first request, and the
 * Coordinator stream resumes from that header (the history snapshot says where to start), so the stream is read with
 * fetch and parsed here, following the WHATWG event-stream rules: LF, CRLF or a lone CR end a line (even split across
 * chunks), "data" lines join with "\n", a blank line dispatches, ":" starts a comment, a leading BOM is dropped.
 */

export type SseMessage = {
  event: string
  data: string
  /** The id given inside this event block only; null when it had none (never inherited from an earlier event). */
  id: string | null
}

export class SseParser {
  private rest = ""
  private cr = false
  private started = false
  private data: string[] = []
  private hasData = false
  private event = ""
  private id: string | null = null
  /** The latest valid "retry:" value, in milliseconds. */
  retry: number | null = null

  feed(chunk: string): SseMessage[] {
    if (!this.started && chunk.length) {
      this.started = true
      if (chunk.charCodeAt(0) === 0xfeff) chunk = chunk.slice(1)
    }
    let text = this.rest + chunk
    this.rest = ""
    // A CR that ended the previous chunk already ended its line: an LF right after it belongs to the same break.
    if (this.cr && text.startsWith("\n")) text = text.slice(1)
    this.cr = false
    const out: SseMessage[] = []
    let pos = 0
    for (;;) {
      const lf = text.indexOf("\n", pos)
      const crAt = text.indexOf("\r", pos)
      const at = lf < 0 ? crAt : crAt < 0 ? lf : Math.min(lf, crAt)
      if (at < 0) break
      const line = text.slice(pos, at)
      if (text[at] === "\r") {
        if (at + 1 < text.length) pos = text[at + 1] === "\n" ? at + 2 : at + 1
        else { pos = at + 1; this.cr = true }
      } else pos = at + 1
      const m = this.line(line)
      if (m) out.push(m)
    }
    this.rest = text.slice(pos)
    return out
  }

  private line(line: string): SseMessage | null {
    if (line === "") {
      const m = this.hasData ? { event: this.event || "message", data: this.data.join("\n"), id: this.id } : null
      this.data = []
      this.hasData = false
      this.event = ""
      this.id = null
      return m
    }
    if (line.startsWith(":")) return null
    const colon = line.indexOf(":")
    const field = colon < 0 ? line : line.slice(0, colon)
    let value = colon < 0 ? "" : line.slice(colon + 1)
    if (value.startsWith(" ")) value = value.slice(1)
    switch (field) {
      case "data": this.data.push(value); this.hasData = true; break
      case "event": this.event = value; break
      case "id": if (!value.includes("\0")) this.id = value; break
      case "retry": if (/^\d+$/.test(value)) this.retry = Number(value); break
    }
    return null
  }
}

export type StreamState = "connecting" | "open" | "reconnecting" | "closed"

/** Reconnection delays: doubling from base up to max, with a little jitter; tests shorten them. */
export const STREAM_TIMING = { baseMs: 1000, maxMs: 15000, maxFailures: 8 }

/**
 * Keeps one stream open: reconnects after a drop with backoff (or the server's "retry:"), sending Last-Event-ID so the
 * server replays what was missed. Gives up ("closed") on a 204, on a 4xx other than 408/429, or after maxFailures
 * attempts in a row that never opened. Returns the function that stops it for good.
 */
export function connectSse(opts: {
  url: string
  lastId: () => string | null
  onMessage: (m: SseMessage) => void
  onState: (s: StreamState, detail?: string) => void
}): () => void {
  let stopped = false
  let ctrl: AbortController | null = null
  let wake: (() => void) | null = null
  let timer: ReturnType<typeof setTimeout> | undefined
  let failures = 0
  let retry: number | null = null

  const sleep = (ms: number) => new Promise<void>((resolve) => { wake = resolve; timer = setTimeout(resolve, ms) })

  const loop = async () => {
    let opened = false
    while (!stopped) {
      ctrl = new AbortController()
      let fatal = ""
      let reason = ""
      try {
        const id = opts.lastId()
        const res = await fetch(opts.url, {
          cache: "no-store",
          headers: { Accept: "text/event-stream", ...(id !== null ? { "Last-Event-ID": id } : {}) },
          signal: ctrl.signal,
        })
        if (res.status === 204 || (res.status >= 400 && res.status < 500 && res.status !== 408 && res.status !== 429)) fatal = `HTTP ${res.status}`
        else if (!res.ok || !res.body) reason = `HTTP ${res.status}`
        else {
          opened = true
          failures = 0
          opts.onState("open")
          const reader = res.body.getReader()
          ctrl.signal.addEventListener("abort", () => { reader.cancel().catch(() => {}) })
          const decoder = new TextDecoder()
          const parser = new SseParser()
          for (;;) {
            const { done, value } = await reader.read()
            if (done || stopped) break
            for (const m of parser.feed(decoder.decode(value, { stream: true }))) if (!stopped) opts.onMessage(m)
            retry = parser.retry ?? retry
          }
          reason = "fin du flux"
        }
      } catch (e) {
        reason = e instanceof Error ? e.message : "réseau"
      }
      if (stopped) return
      if (fatal) { opts.onState("closed", fatal); return }
      failures++
      if (failures > STREAM_TIMING.maxFailures) { opts.onState("closed", reason); return }
      opts.onState(opened ? "reconnecting" : "connecting", reason)
      const backoff = Math.min(STREAM_TIMING.maxMs, STREAM_TIMING.baseMs * 2 ** (failures - 1))
      await sleep(retry ?? Math.round(backoff * (0.8 + Math.random() * 0.4)))
    }
  }
  void loop()
  return () => {
    stopped = true
    ctrl?.abort()
    clearTimeout(timer)
    wake?.()
  }
}
