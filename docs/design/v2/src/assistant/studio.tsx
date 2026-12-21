import { useEffect, useState } from "react"
import { ArrowLeftIcon, ChatCircleDotsIcon, CheckIcon, ShieldWarningIcon, SparkleIcon, WarningIcon, ArrowCounterClockwiseIcon, FlowArrowIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Checkbox } from "@/components/ui/checkbox"
import { Label } from "@/components/ui/label"
import { Textarea } from "@/components/ui/textarea"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { CodeBlock, CodeBlockContent, CodeBlockHeader, CodeBlockLine, CodeBlockTitle } from "@/components/ui/code-block"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import { cn } from "@/lib/utils"
import { useShell } from "@/shell/shell"
import { Glyph } from "./glyph"
import { SectionTitle, Tone, WhoName } from "./bits"
import { DecisionFlow } from "./flow"
import { CONFIRM, type Icon, type StepKind, type Workflow } from "./model"
import { useStore } from "./store"

const STATE: Record<Workflow["state"], { label: string; tone: "accent" | "ok" | "neutral" }> = {
  failing: { label: "Failing", tone: "accent" }, active: { label: "Active", tone: "ok" }, draft: { label: "Draft", tone: "neutral" }, paused: { label: "Paused", tone: "neutral" },
}
const ORDER: Workflow["state"][] = ["failing", "active", "draft", "paused"]

export function Workflows() {
  const { v, openWorkflow } = useStore()
  const { data, setTasks } = useShell()
  useEffect(() => setTasks([]), [setTasks])
  return (
    <div className="mx-auto flex w-full max-w-4xl flex-col gap-6 p-4 @3xl:p-6 @5xl:p-8">
      <header>
        <h1 className="font-heading text-2xl font-semibold tracking-tight">Workflows</h1>
        <p className="max-w-prose text-muted-foreground">How the team handles a kind of thing, step by step, with what it may and may never do. A workflow can wait for days; a decision flow inside it only chooses.</p>
      </header>
      {data === "empty" || v.workflows.length === 0 ? (
        <Empty className="border"><EmptyHeader><EmptyMedia variant="icon"><FlowArrowIcon /></EmptyMedia><EmptyTitle>No workflows yet</EmptyTitle>
          <EmptyDescription>Describe what you want handled to the Coordinator, for example “when the school sends a bill, remind me two days before it’s due”. It drafts a workflow with test cases; nothing runs until you activate it.</EmptyDescription></EmptyHeader>
          <Button><SparkleIcon /> Describe a workflow</Button></Empty>
      ) : ORDER.map((st) => {
        const rows = v.workflows.filter((w) => w.state === st)
        if (!rows.length) return null
        return (
          <section key={st} aria-labelledby={`wf-${st}`} className="flex flex-col gap-2">
            <SectionTitle id={`wf-${st}`} count={rows.length}>{STATE[st].label}</SectionTitle>
            <ul className="grid gap-2 @2xl:grid-cols-2">
              {rows.map((w) => (
                <li key={w.id}>
                  <button type="button" onClick={() => openWorkflow(w.id)} className={cn("flex h-full w-full flex-col gap-1.5 rounded-xl border bg-card p-4 text-left hover:bg-muted/50", st === "failing" && "border-warn/40")}>
                    <div className="flex w-full items-center gap-2">
                      <span className="min-w-0 flex-1 font-medium [overflow-wrap:anywhere]">{w.name}</span>
                      <span className="text-xs text-muted-foreground">{w.ver}</span>
                    </div>
                    <div className="text-xs text-muted-foreground [overflow-wrap:anywhere]">{w.trig}</div>
                    <div className={cn("text-xs [overflow-wrap:anywhere]", st === "failing" ? "text-warn" : "text-muted-foreground")}>{w.last}</div>
                    <WhoName who={w.owner} plain className="mt-1 text-xs text-muted-foreground" />
                  </button>
                </li>
              ))}
            </ul>
          </section>
        )
      })}
    </div>
  )
}

const KIND: Record<StepKind, { icon: Icon; label: string }> = {
  event: { icon: "bolt", label: "Trigger" }, schedule: { icon: "clock", label: "Schedule" }, flow: { icon: "diamond", label: "Decide" }, create: { icon: "plus", label: "Create" },
  wait: { icon: "wait", label: "Wait" }, call: { icon: "call", label: "Call" }, act: { icon: "bolt", label: "Act" }, record: { icon: "list", label: "Record" }, ask: { icon: "q", label: "Ask" },
}

export function Studio() {
  const { s, v, nav, setNav } = useStore()
  const { setScreen, setTasks, data } = useShell()
  const w = v.workflows.find((x) => x.id === nav.wf) ?? v.workflows[0]
  useEffect(() => {
    setTasks([
      { label: "Grant the new permission", note: "Owner-only: an agent can prepare the change, never grant it.", steps: [{ ref: "Grant this permission", action: "check" }] },
    ])
  }, [setTasks])
  if (!w || data === "empty") return <div className="p-8"><Empty className="border"><EmptyHeader><EmptyTitle>No workflow open</EmptyTitle></EmptyHeader></Empty></div>
  const st = v.steps(w.id)
  const runs = v.runs(w.id)
  const editable = w.id === "childcare"
  return (
    <div className={cn("mx-auto grid w-full max-w-6xl gap-6 p-4 @3xl:p-6 @5xl:p-8", nav.studioTab !== "flow" && "@3xl:grid-cols-[minmax(0,1fr)_20rem] @5xl:grid-cols-[minmax(0,1fr)_24rem]")}>
      <div className="flex min-w-0 flex-col gap-5">
        <div>
          <Button variant="ghost" size="sm" className="-ml-2 text-muted-foreground @max-md:hidden" onClick={() => setScreen("workflows")}><ArrowLeftIcon /> Workflows</Button>
          <div className="mt-1 flex flex-wrap items-center gap-2">
            <h1 className="font-heading text-2xl font-semibold tracking-tight [overflow-wrap:anywhere]">{w.name}</h1>
            <Tone tone={STATE[w.state].tone}>{STATE[w.state].label} · {w.ver}</Tone>
          </div>
          <p className="mt-1 text-muted-foreground [overflow-wrap:anywhere]">{w.trig}. Owned by <WhoName who={w.owner} />.</p>
        </div>

        <Tabs value={nav.studioTab} onValueChange={(t) => setNav({ studioTab: t as typeof nav.studioTab })}>
          <TabsList aria-label="Workflow view" variant="line">
            <TabsTrigger value="workflow">Steps</TabsTrigger>
            {w.graph && <TabsTrigger value="flow">Decision flow</TabsTrigger>}
            <TabsTrigger value="runs">Runs <span className="num text-muted-foreground">{runs.length}</span></TabsTrigger>
          </TabsList>
          <TabsContent value="workflow" className="mt-4 flex flex-col gap-5">
            <ol className="relative flex flex-col gap-0" aria-label="Steps">
              {st.map((x, i) => (
                <li key={i} className="grid grid-cols-[2rem_minmax(0,1fr)] gap-3">
                  <div className="flex flex-col items-center">
                    <span className={cn("flex size-8 items-center justify-center rounded-full border bg-card", x.warn && "border-warn/50 text-warn", x.k === "flow" && "rounded-md rotate-0")}><Glyph icon={KIND[x.k].icon} /></span>
                    {i < st.length - 1 && <span aria-hidden className="w-px flex-1 bg-border" />}
                  </div>
                  <div className={cn("mb-3 min-w-0 rounded-lg border bg-card px-3 py-2.5", x.tag && "border-accent-text/40 bg-tint/40", x.warn && "border-warn/40")}>
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-[11px] uppercase tracking-wide text-muted-foreground">{KIND[x.k].label}</span>
                      {x.tag && <Tone tone="accent">{x.tag}</Tone>}
                    </div>
                    <div className="font-medium [overflow-wrap:anywhere]">{x.title}</div>
                    {x.sub && <div className="text-xs text-muted-foreground [overflow-wrap:anywhere]">{x.sub}</div>}
                    {x.toFlow && <button type="button" className="mt-1 text-xs text-accent-text hover:underline" onClick={() => setNav({ studioTab: "flow" })}>Open the decision flow</button>}
                  </div>
                </li>
              ))}
            </ol>
            <div className="grid gap-3 @xl:grid-cols-2">
              <div className="rounded-xl border bg-card p-4">
                <div className="mb-2 text-xs font-medium text-muted-foreground">May</div>
                <ul className="flex flex-col gap-1.5">{w.can.map((c, i) => <li key={c} className="flex items-start gap-2"><CheckIcon className={cn("mt-0.5 size-4 shrink-0", i === w.newCan ? "text-warn" : "text-ok")} /><span className="[overflow-wrap:anywhere]">{c}{i === w.newCan && <span className="ml-1 text-xs text-warn">granted by you</span>}</span></li>)}</ul>
              </div>
              <div className="rounded-xl border bg-card p-4">
                <div className="mb-2 text-xs font-medium text-muted-foreground">Never</div>
                <ul className="flex flex-col gap-1.5">{w.never.map((c) => <li key={c} className="flex items-start gap-2"><span aria-hidden className="mt-2 h-px w-3 shrink-0 bg-muted-foreground" /><span>{c}</span></li>)}</ul>
              </div>
            </div>
          </TabsContent>
          {w.graph && <TabsContent value="flow" className="mt-4"><DecisionFlow hasReceipt={!!s.receipt} /></TabsContent>}
          <TabsContent value="runs" className="mt-4">
            <ul className="flex flex-col divide-y rounded-xl border bg-card">
              {runs.map((r) => (
                <li key={r.id} className="flex flex-col gap-1 px-4 py-3">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="num text-xs text-muted-foreground">{r.id}</span>
                    <span className="min-w-0 flex-1 font-medium [overflow-wrap:anywhere]">{r.title}</span>
                    <Tone tone={r.status === "failed" ? "accent" : r.status === "waiting" ? "neutral" : "ok"}>{r.status}</Tone>
                  </div>
                  <div className="font-mono text-[11px] text-muted-foreground [overflow-wrap:anywhere]">{r.path}</div>
                  <div className="text-xs text-muted-foreground">{r.when}</div>
                </li>
              ))}
            </ul>
          </TabsContent>
        </Tabs>
      </div>
      <aside className="min-w-0">{editable ? <EditPanel /> : <NotEditable />}</aside>
    </div>
  )
}

function NotEditable() {
  return (
    <div className="rounded-xl border border-dashed p-4 text-muted-foreground">
      <ChatCircleDotsIcon className="mb-2 size-5" />
      Changes go through the Coordinator: describe what you want, it asks what it needs, shows the difference and the test cases, and nothing changes until you activate. The full flow is shown on Childcare invoices.
    </div>
  )
}

const ASK = {
  earlier: { prompt: "Remind me 4 days before the due date instead of 2.", q: "For every childcare bill, or only after-school care?", opts: [["all", "Every childcare bill"], ["after", "Only after-school care"]] as const },
  delete: { prompt: "Once the receipt is saved, get rid of the Régie confirmation mail.", q: "Move it to Trash, where it stays 30 days, or delete it for good?", opts: [["trash", "Move to Trash"], ["delete", "Delete permanently"]] as const },
}

function EditPanel() {
  const { s, run } = useStore()
  const [text, setText] = useState("")
  const e = s.edit
  const ask = e ? ASK[e.scn] : null
  const newPerm = e?.scn === "delete"
  const diff = !e ? [] : e.scn === "earlier"
    ? [["removed", "remind: 2 days before due, 18:00, Telegram › Budget"], ["added", e.choice === "after" ? "remind: 4 days before due for after-school care, 2 days for others" : "remind: 4 days before due, 18:00, Telegram › Budget"]]
    : [["default", "after match-receipt:"], ["added", `  ${e.choice === "delete" ? "delete" : "move to Trash"}: the Régie confirmation mail`], ["added", "  only if: receipt PDF saved in Documents › School"], ["added", `permission: ${e.choice === "delete" ? "delete" : "move"} mail from regie-periscolaire@…`]]
  const tests = !e ? [] : e.scn === "earlier"
    ? [["November invoice, due Thu 10 Dec", s.paid ? "already paid: no reminder" : "reminder moves to Sun 6 Dec"], ["Canteen invoice, due Mon 7 Dec", e.choice === "after" ? "unchanged: Sat 5 Dec" : "Thu 3 Dec (already paid: none)"], ["Invoice due in 3 days", "reminder today at 18:00, not in the past"], ["Paid before the reminder", "reminder cancelled"]]
    : [["Receipt matched, PDF saved", e.choice === "delete" ? "confirmation deleted" : "confirmation moved to Trash"], ["Receipt matched, PDF not saved", "mail kept; Budget tells you why"], ["Ambiguous receipt, not answered", "mail kept until you answer"], ["Mail from another sender", "never touched"]]
  return (
    <section aria-labelledby="edit" className="flex flex-col gap-3 rounded-xl border bg-card p-4 @3xl:sticky @3xl:top-4">
      <SectionTitle id="edit">Change with the Coordinator</SectionTitle>
      {!e && (
        <>
          <p className="text-xs text-muted-foreground">Say what you want in plain words. Nothing changes until you activate it.</p>
          <div className="flex flex-col gap-2">
            {(Object.keys(ASK) as (keyof typeof ASK)[]).map((k) => {
              const done = k === "earlier" ? s.earlier : !!s.delRule
              return (
                <Button key={k} variant="outline" disabled={done} className="pressable h-auto justify-start py-2 text-left whitespace-normal" onClick={() => run({ type: "startEdit", scn: k })}>
                  <ChatCircleDotsIcon /> <span>“{ASK[k].prompt}”{done && <span className="block text-xs text-muted-foreground">Already in this version</span>}</span>
                </Button>
              )
            })}
          </div>
          <form className="flex flex-col gap-2" onSubmit={(ev) => { ev.preventDefault(); if (!text.trim()) return; run({ type: "startEdit", scn: /delet|trash|supprim|mail/i.test(text) ? "delete" : "earlier" }); setText("") }}>
            <Label htmlFor="edit-text" className="sr-only">Describe a change</Label>
            <Textarea id="edit-text" value={text} onChange={(ev) => setText(ev.target.value)} placeholder="Or describe another change…" rows={2} />
            <Button type="submit" size="sm" className="self-end pressable" disabled={!text.trim()}>Ask</Button>
          </form>
          {(s.earlier || s.delRule) && (
            <Button variant="ghost" size="sm" className="self-start" onClick={() => run({ type: "say", text: "Version history lists every change with who made it (simulated)." })}>Version history</Button>
          )}
        </>
      )}
      {e && ask && (
        <div className="flex flex-col gap-3">
          <div className="self-end max-w-[90%] rounded-lg bg-tint px-3 py-2 text-[13px]">{ask.prompt}</div>
          <div className="flex items-start gap-2"><WhoName who="coord" className="mt-0.5 text-xs" /></div>
          <div className="max-w-[95%] rounded-lg bg-muted px-3 py-2 text-[13px]">{ask.q}</div>
          {e.step === 1 && (
            <div className="flex flex-wrap gap-2">
              {ask.opts.map(([k, l]) => <Button key={k} size="sm" variant="outline" className="pressable" onClick={() => run({ type: "chooseEdit", c: k })}>{l}</Button>)}
            </div>
          )}
          {e.step >= 2 && (
            <>
              <div className="self-end rounded-lg bg-tint px-3 py-2 text-[13px]">{ask.opts.find(([k]) => k === e.choice)?.[1]}</div>
              <div className={cn("flex items-start gap-2 rounded-lg border px-3 py-2 text-xs", newPerm ? "border-warn/40 bg-warn/5" : "bg-background")}>
                {newPerm ? <ShieldWarningIcon className="mt-0.5 size-4 shrink-0 text-warn" /> : <CheckIcon className="mt-0.5 size-4 shrink-0 text-ok" />}
                <span>{newPerm ? "New permission. This workflow has never touched mail; it would now " + (e.choice === "delete" ? "delete it, permanently." : "move it to Trash.") : "Ordinary change. Same permissions; only the timing moves."}</span>
              </div>
              <CodeBlock>
                <CodeBlockHeader><CodeBlockTitle>Change to {e.step === 3 ? `v${e.v}` : "the next version"}</CodeBlockTitle></CodeBlockHeader>
                <CodeBlockContent wrap className="text-xs">
                  {diff.map(([k, l], i) => <CodeBlockLine key={i} variant={k as "added" | "removed" | "default"}>{l}</CodeBlockLine>)}
                </CodeBlockContent>
              </CodeBlock>
              <div>
                <div className="mb-1.5 text-xs font-medium text-muted-foreground">Test cases · {tests.length} of {tests.length} pass</div>
                <ul className="flex flex-col gap-1">
                  {tests.map(([c, r]) => <li key={c} className="flex items-start gap-2 text-xs"><CheckIcon className="mt-0.5 size-3.5 shrink-0 text-ok" /><span><span className="text-foreground">{c}</span> <span className="text-muted-foreground">→ {r}</span></span></li>)}
                </ul>
              </div>
              {e.step === 2 && (
                <>
                  {newPerm && (
                    <div className="flex items-start gap-2 rounded-lg border p-3">
                      <Checkbox id="grant" checked={e.grant} onCheckedChange={() => run({ type: "toggleGrant" })} aria-label="Grant this permission" data-agent-confirm={CONFIRM.grant} />
                      <Label htmlFor="grant" className="text-[13px] font-normal leading-snug">Allow Childcare invoices to {e.choice === "delete" ? "delete" : "move to Trash"} mail from the Régie, after the receipt is saved</Label>
                    </div>
                  )}
                  {e.choice === "delete" && <p className="flex items-start gap-1.5 text-xs text-warn"><WarningIcon className="mt-0.5 size-3.5 shrink-0" />Permanent deletion can’t be undone. Trash is the safer choice.</p>}
                  <div className="flex gap-2">
                    <Button className="pressable" disabled={newPerm && !e.grant} onClick={() => run({ type: "activate" })} aria-label="Activate this version">Activate</Button>
                    <Button variant="ghost" onClick={() => run({ type: "discardEdit" })}>Discard</Button>
                  </div>
                </>
              )}
              {e.step === 3 && (
                <div className="flex flex-col gap-2 rounded-lg border border-ok/30 bg-ok/5 p-3">
                  <div className="flex items-center gap-2 font-medium"><CheckIcon className="text-ok" /> v{e.v} is active</div>
                  <p className="text-xs text-muted-foreground">{e.scn === "earlier" && s.earlierMoved ? "Budget moved the open November reminder to Sun 6 Dec and said so in Telegram › Budget." : "It applies from the next run. Past runs keep the version they ran with."}</p>
                  <div className="flex gap-2">
                    <Button size="sm" variant="outline" onClick={() => run({ type: "revert" })}><ArrowCounterClockwiseIcon /> Revert</Button>
                    <Button size="sm" variant="ghost" onClick={() => run({ type: "discardEdit" })}>Done</Button>
                  </div>
                </div>
              )}
            </>
          )}
        </div>
      )}
    </section>
  )
}
