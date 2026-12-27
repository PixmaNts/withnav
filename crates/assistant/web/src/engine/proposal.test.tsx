// @vitest-environment jsdom
import { createPortal } from "react-dom"
import { useLayoutEffect, useMemo, useRef, useState } from "react"
import { cleanup, configure, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { ChatLabelsContext, NAV_LABELS, Transcript, emptyView, reduce, type Envelope, type SessionView } from "@withnav/chat"
import { Drawings, placed } from "./drawn"
import { DEFINITION_SAVED, PROPOSAL_ANSWERED, Proposal } from "./proposal"

// jsdom has no top layer and no layout.
configure({ defaultHidden: true })

const VIEW = {
  id: "proposal-1", kind: "persona", target: "budget", state: "open", summary: "Modifier le persona « budget »", persona: "coordinator", conversation: "c1",
  lines: [{ label: "Description", value: "Household budget" }], text: { title: "Nouveau rôle", markdown: "Tenez le budget." },
  accept: "Enregistrer", link: "#personas/budget", blocked: null as string | null, shown: "v1",
}
let view: typeof VIEW
let answer: { status: number; body?: unknown }
let posted: unknown[]
beforeEach(() => {
  view = VIEW
  answer = { status: 204 }
  posted = []
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} })
  vi.stubGlobal("fetch", async (path: string, init: RequestInit = {}) => {
    if (path === "/api/v1/proposals/proposal-1/answer") {
      const sent = JSON.parse(String(init.body)) as { accept: boolean }
      posted.push(sent)
      if (answer.status === 204) view = { ...view, state: sent.accept ? "accepted" : "refused" }
      return new Response(answer.status === 204 ? null : JSON.stringify(answer.body), { status: answer.status })
    }
    if (path === "/api/v1/proposals/proposal-1") return new Response(JSON.stringify(view), { status: 200 })
    return new Response("{}", { status: 404 })
  })
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const proposal = () => screen.findByRole("article", { name: VIEW.summary })

describe("a proposal", () => {
  it("shows what is proposed and accepts the version shown, once", async () => {
    const saved: unknown[] = [], answered = vi.fn()
    const listen = (e: Event) => saved.push((e as CustomEvent).detail)
    window.addEventListener(DEFINITION_SAVED, listen)
    const onAnswered = vi.fn()
    window.addEventListener(PROPOSAL_ANSWERED, answered)
    render(<Proposal id="proposal-1" away onAnswered={onAnswered} />)
    const card = within(await proposal())
    expect(card.getByText("Household budget")).toBeTruthy()
    expect(card.getByText("Tenez le budget.")).toBeTruthy()
    expect(card.getByRole("link", { name: /Sa conversation/ }).getAttribute("href")).toBe("#conversation/coordinator/c1")
    expect(posted).toEqual([])
    fireEvent.click(card.getByRole("button", { name: "Enregistrer" }))
    await waitFor(() => expect(card.getByRole("status").textContent).toBe("Acceptée."))
    expect(posted).toEqual([{ shown: "v1", accept: true }])
    expect(card.queryByRole("button")).toBeNull()
    expect(card.getByRole("link", { name: /Ouvrir/ }).getAttribute("href")).toBe("#personas/budget")
    expect(saved).toEqual(["budget"])
    expect(answered).toHaveBeenCalledOnce()
    expect(onAnswered).toHaveBeenCalledWith({ text: "Modifier le persona « budget » : acceptée.", bad: false })
    window.removeEventListener(DEFINITION_SAVED, listen)
    window.removeEventListener(PROPOSAL_ANSWERED, answered)
  })

  it("is refused without a write elsewhere", async () => {
    render(<Proposal id="proposal-1" />)
    fireEvent.click(await screen.findByRole("button", { name: "Écarter" }))
    await waitFor(() => expect(within(screen.getByRole("article")).getByRole("status").textContent).toBe("Écartée : rien n’a été écrit."))
    expect(posted).toEqual([{ shown: "v1", accept: false }])
  })

  it("says why it can no longer be accepted", async () => {
    view = { ...VIEW, blocked: "Ce persona a changé depuis cette proposition." }
    render(<Proposal id="proposal-1" />)
    const card = within(await proposal())
    expect(card.getByRole("alert").textContent).toBe("Ce persona a changé depuis cette proposition.")
    expect((card.getByRole("button", { name: "Enregistrer" }) as HTMLButtonElement).disabled).toBe(true)
    expect((card.getByRole("button", { name: "Écarter" }) as HTMLButtonElement).disabled).toBe(false)
  })

  it.each([
    [{ status: 409, body: { code: "proposal_changed", errors: [] } }, /a changé depuis son affichage/],
    [{ status: 422, body: { code: "proposal_invalid", errors: [{ code: "proposal_invalid", path: "", message: "the disk is full" }] } }, /^Refusé : the disk is full$/],
    [{ status: 502 }, /^Réponse non confirmée/],
  ])("reads what Bosco says after %o, and sends the answer once", async (refusal, text) => {
    answer = refusal
    render(<Proposal id="proposal-1" />)
    fireEvent.click(await screen.findByRole("button", { name: "Enregistrer" }))
    await waitFor(() => expect(screen.getByRole("status").textContent).toMatch(text))
    expect(posted).toHaveLength(1)
    expect(screen.getByRole("button", { name: "Enregistrer" })).toBeTruthy()
  })
})

function conversation(metadata: object, status = "ok"): SessionView {
  let seq = 0
  const event = (kind: string, payload: object) => ({ kind, seq: ++seq, payload, schema_version: 1, event_id: `e${seq}`, session_id: "c1", actor_id: "agent:main", occurred_at: "2026-12-23T10:00:00Z" }) as unknown as Envelope
  return [event("message.received", { source: "user:http", content: "un budget", message_id: "m" }), event("turn.start", { turn_id: "t" }),
    event("tool.pre_call", { tool_call_id: "p", name: "persona_propose", args: { persona: "budget" }, turn_id: "t" }),
    event("tool.post_call", { tool_call_id: "p", status, output: "{}", metadata, turn_id: "t" })].reduce(reduce, emptyView())
}

function Thread({ view }: { view: SessionView }) {
  const host = useRef<HTMLDivElement>(null)
  const [root, setRoot] = useState<ShadowRoot | null>(null)
  useLayoutEffect(() => setRoot(host.current!.shadowRoot ?? host.current!.attachShadow({ mode: "open" })), [])
  const shown = useMemo(() => placed(view), [view])
  return (
    <div ref={host} data-testid="host">
      <Drawings view={view} host={host} persona="coordinator" conversation="c1" />
      {root && createPortal(<ChatLabelsContext.Provider value={NAV_LABELS}><Transcript view={shown} onAnswer={async () => {}} /></ChatLabelsContext.Provider>, root)}
    </div>
  )
}

describe("a proposal in its conversation", () => {
  it("stands in the place of the call that prepared it", async () => {
    render(<Thread view={conversation({ proposal: "proposal-1" })} />)
    const article = await proposal()
    const slot = screen.getByTestId("host").shadowRoot!.querySelector("slot")!
    expect(slot.name).toBe(article.closest("[slot]")!.getAttribute("slot"))
  })

  it("is not shown for a call that was refused", () => {
    render(<Thread view={conversation({ proposal: "proposal-1" }, "error")} />)
    expect(screen.getByTestId("host").shadowRoot!.querySelector("slot")).toBeNull()
  })
})
