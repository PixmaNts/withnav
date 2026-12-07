import { useEffect } from "react"
import { ArrowLeftIcon, ArrowSquareOutIcon, CheckIcon, XIcon, MinusIcon, TrayIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { Trace, TraceDescription, TraceIcon, TraceLine, TraceTitle } from "@/components/ui/trace"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import { cn } from "@/lib/utils"
import { useShell } from "@/shell/shell"
import { Glyph } from "./glyph"
import { Facts, SectionTitle, Tone, WhoName } from "./bits"
import { AckCard, NeedCard } from "./need-card"
import { WHO, type Group, type Item } from "./model"
import { useStore } from "./store"

const GROUPS: { id: Group; label: string; hint: string }[] = [
  { id: "you", label: "Your move", hint: "Only you can do the next step" },
  { id: "team", label: "The team is on it", hint: "A persona owns the next step" },
  { id: "outside", label: "Waiting on someone else", hint: "Chased on a date, not forgotten" },
  { id: "watching", label: "Watching", hint: "Checks on a schedule; writes only when it matters" },
  { id: "done", label: "Done", hint: "Late documents attach here without reopening" },
]

export function Work() {
  const { v, nav, setNav, openItem } = useStore()
  const { data } = useShell()
  const all = Object.values(v.items)
  const isOpen = (i: Item) => i.group !== "done"
  const counts = { open: all.filter(isOpen).length, done: all.length - all.filter(isOpen).length, all: all.length }
  const pick = all.filter((i) => nav.workTab === "all" || (nav.workTab === "open" ? isOpen(i) : !isOpen(i)))
  return (
    <div className="mx-auto flex w-full max-w-4xl flex-col gap-5 p-4 @3xl:p-6 @5xl:p-8">
      <header className="flex flex-col gap-3 @lg:flex-row @lg:items-end">
        <div className="flex-1">
          <h1 className="font-heading text-2xl font-semibold tracking-tight">Work</h1>
          <p className="text-muted-foreground">Every thing the team is carrying, by who has the next move.</p>
        </div>
        <Tabs value={nav.workTab} onValueChange={(t) => setNav({ workTab: t as typeof nav.workTab })}>
          <TabsList aria-label="Which work">
            <TabsTrigger value="open">Open <span className="num text-muted-foreground">{counts.open}</span></TabsTrigger>
            <TabsTrigger value="done">Done <span className="num text-muted-foreground">{counts.done}</span></TabsTrigger>
            <TabsTrigger value="all">All</TabsTrigger>
          </TabsList>
        </Tabs>
      </header>
      {data === "empty" || pick.length === 0 ? (
        <Empty className="border">
          <EmptyHeader>
            <EmptyMedia variant="icon"><TrayIcon /></EmptyMedia>
            <EmptyTitle>{data === "empty" ? "No work yet" : nav.workTab === "done" ? "Nothing done yet" : "Nothing open"}</EmptyTitle>
            <EmptyDescription>A work item appears when a workflow or a persona takes something on: a bill, a form, a watch, an incident.</EmptyDescription>
          </EmptyHeader>
        </Empty>
      ) : GROUPS.map((g) => {
        const rows = pick.filter((i) => i.group === g.id)
        if (!rows.length) return null
        return (
          <section key={g.id} aria-labelledby={`g-${g.id}`} className="flex flex-col gap-2">
            <SectionTitle id={`g-${g.id}`} count={rows.length} aside={<span className="hidden @md:inline">{g.hint}</span>}>{g.label}</SectionTitle>
            <ul className="flex flex-col divide-y rounded-xl border bg-card">
              {rows.map((i) => (
                <li key={i.id}>
                  <button type="button" onClick={() => openItem(i.id)} className="flex w-full items-start gap-3 px-4 py-3 text-left hover:bg-muted/60">
                    <Glyph icon={i.icon} className="mt-0.5 text-muted-foreground" />
                    <div className="min-w-0 flex-1">
                      <div className="font-medium [overflow-wrap:anywhere]">{i.title}</div>
                      <div className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground">
                        <span>{i.domain}</span><span aria-hidden>·</span><span className="[overflow-wrap:anywhere]">{i.short}</span>
                      </div>
                    </div>
                    <div className="flex shrink-0 flex-col items-end gap-1">
                      <Tone tone={i.tone}>{i.status.split(" · ")[0]}</Tone>
                      <span className="text-xs text-muted-foreground">{i.due}</span>
                    </div>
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

export function Detail() {
  const { s, v, nav, run, openWorkflow } = useStore()
  const { setScreen, setTasks, data } = useShell()
  const item = v.items[nav.item] ?? Object.values(v.items)[0]
  const need = item ? v.needs.find((n) => n.item === item.id && n.open && (n.id !== "rcpt" || item.qId === "rcpt")) ?? (item?.qId ? v.needs.find((n) => n.id === item.qId && n.open) : undefined) : undefined
  const ack = need ? undefined : item?.qId && s.ack[item.qId] ? { id: item.qId, a: s.ack[item.qId] } : undefined

  useEffect(() => {
    setTasks(item ? [
      { label: "Read this item’s facts", note: "Read only: the agent queries the page.", steps: [] },
      ...item.actions.filter((a) => a.cmd).map((a) => ({ label: `${a.label}`, note: a.confirm ? "Owner-only: you are asked first." : "Ordinary action.", steps: [{ ref: `${a.label} — ${item.title}`, action: "press" }] })),
    ] : [])
  }, [item, setTasks])

  if (!item || data === "empty") {
    return <div className="p-8"><Empty className="border"><EmptyHeader><EmptyTitle>No item</EmptyTitle><EmptyDescription>Open one from Today or Work.</EmptyDescription></EmptyHeader></Empty></div>
  }
  const wf = item.wf ? v.workflows.find((w) => w.id === item.wf) : null
  return (
    <div className="mx-auto grid w-full max-w-6xl gap-6 p-4 @3xl:p-6 @5xl:p-8 @3xl:grid-cols-[minmax(0,1fr)_17rem] @5xl:grid-cols-[minmax(0,1fr)_20rem]">
      <div className="flex min-w-0 flex-col gap-6">
        <div>
          <Button variant="ghost" size="sm" className="-ml-2 text-muted-foreground @max-md:hidden" onClick={() => setScreen("work")}><ArrowLeftIcon /> Work</Button>
          <div className="mt-2 flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            <Glyph icon={item.icon} />{WHO[item.owner].name !== item.domain && <><span>{item.domain}</span><span aria-hidden>·</span></>}<span>owned by</span><WhoName who={item.owner} />
          </div>
          <h1 className="mt-1 font-heading text-2xl font-semibold tracking-tight [overflow-wrap:anywhere]">{item.title}</h1>
          <div className="mt-2"><Tone tone={item.tone}>{item.status}</Tone></div>
        </div>

        <section aria-label="Next move" className="flex flex-col divide-y rounded-xl border bg-card">
          {[
            ["Next move", <WhoName key="w" who={item.next} />],
            ["Waiting for", item.waiting],
            ["Why", item.why],
          ].map(([k, val]) => (
            <div key={k as string} className="grid grid-cols-[6.5rem_minmax(0,1fr)] gap-3 px-4 py-2.5">
              <div className="text-muted-foreground">{k}</div>
              <div className="[overflow-wrap:anywhere]">{val}</div>
            </div>
          ))}
        </section>

        {need && <section aria-label="Decision"><NeedCard need={need} compact /></section>}
        {ack && <AckCard id={ack.id} ack={ack.a} title={item.title} />}

        {item.actions.length > 0 && !need && (
          <div className="flex flex-wrap gap-2">
            {item.actions.map((a) => (
              <Button key={a.label} variant={a.variant ?? "default"} aria-label={`${a.label} — ${item.title}`} data-agent-confirm={a.confirm}
                onClick={() => a.cmd && run(a.cmd)} className="pressable">{a.label === "Open offer" && <ArrowSquareOutIcon />}{a.label}</Button>
            ))}
          </div>
        )}

        {item.watch && <Watch item={item} />}
        {item.incident && <Incident item={item} />}

        <section aria-labelledby="facts" className="flex flex-col gap-3">
          <SectionTitle id="facts">{item.factsTitle}</SectionTitle>
          <div className="rounded-xl border bg-card p-4"><Facts rows={item.facts} /></div>
        </section>

        <section aria-labelledby="hand" className="flex flex-col gap-3">
          <SectionTitle id="hand" aside="who did what">Handoffs</SectionTitle>
          <Trace className="gap-2 rounded-xl border bg-card p-4">
            {item.handoffs.map((h, i) => (
              <TraceLine key={i} className="w-full items-start gap-2 text-foreground">
                <TraceIcon className="mt-1"><span className="block size-2 rounded-full" style={{ background: WHO[h.who].color }} /></TraceIcon>
                <TraceTitle className="min-w-0 flex-1 font-normal whitespace-normal [overflow-wrap:anywhere]"><b className="font-medium">{WHO[h.who].name}</b> {h.text}</TraceTitle>
                <TraceDescription className="shrink-0 text-xs">{h.t}</TraceDescription>
              </TraceLine>
            ))}
          </Trace>
        </section>
      </div>

      <aside className="flex min-w-0 flex-col gap-6">
        <section aria-labelledby="ev" className="flex flex-col gap-3">
          <SectionTitle id="ev">Evidence</SectionTitle>
          <ul className="flex flex-col gap-2">
            {item.evidence.map((e) => (
              <li key={e.title} className="flex items-start gap-2.5 rounded-lg border bg-card p-3">
                <Glyph icon={e.icon} className="mt-0.5 text-muted-foreground" />
                <div className="min-w-0 flex-1">
                  <div className="text-[13px] font-medium [overflow-wrap:anywhere]" title={e.title}>{e.title}</div>
                  <div className="text-xs text-muted-foreground [overflow-wrap:anywhere]">{e.sub}</div>
                  {e.go && e.go.screen === "studio" && (
                    <button type="button" className="mt-1 text-xs text-accent-text hover:underline" onClick={() => openWorkflow(e.go!.screen === "studio" ? (e.go as { wf: string }).wf : "", (e.go as { tab?: "runs" }).tab)}>{e.goLabel}</button>
                  )}
                </div>
              </li>
            ))}
          </ul>
        </section>
        {wf && (
          <section aria-labelledby="wf" className="flex flex-col gap-2">
            <SectionTitle id="wf">Workflow</SectionTitle>
            <button type="button" onClick={() => openWorkflow(wf.id)} className="flex items-center gap-2 rounded-lg border bg-card p-3 text-left hover:bg-muted/60">
              <Glyph icon="flow" className="text-muted-foreground" />
              <span className="min-w-0 flex-1"><span className="block font-medium">{wf.name} <span className="font-normal text-muted-foreground">{wf.ver}</span></span><span className="block text-xs text-muted-foreground">{wf.trig}</span></span>
            </button>
          </section>
        )}
        <p className="text-xs text-muted-foreground">{item.created}</p>
      </aside>
    </div>
  )
}

function Watch({ item }: { item: Item }) {
  const w = item.watch!
  const max = 300, min = 200, W = 320, H = 96
  const x = (i: number) => 8 + (i * (W - 16)) / Math.max(1, w.hist.length - 1)
  const y = (p: number) => H - 12 - ((p - min) / (max - min)) * (H - 24)
  const path = w.hist.map((h, i) => `${i ? "L" : "M"}${x(i)},${y(h.p)}`).join(" ")
  return (
    <section aria-labelledby="watch" className="flex flex-col gap-3">
      <SectionTitle id="watch" aside={w.offer === "active" ? "Suggested until Thu 3 Dec" : w.offer === "expired" ? "Offer ended Thu · still watching" : "Hidden · still watching"}>Price</SectionTitle>
      <figure className="rounded-xl border bg-card p-4">
        <svg viewBox={`0 0 ${W} ${H}`} className="h-28 w-full" role="img" aria-label={`Best price over time; target under €${w.target}`}>
          <line x1="0" x2={W} y1={y(w.target)} y2={y(w.target)} stroke="var(--color-border)" strokeDasharray="3 3" />
          <text x={W - 4} y={y(w.target) - 4} textAnchor="end" fontSize="10" fill="var(--color-muted-foreground)">target €{w.target}</text>
          <path d={path} fill="none" stroke="var(--car)" strokeWidth="2" strokeLinejoin="round" />
          {w.hist.map((h, i) => <circle key={h.d} cx={x(i)} cy={y(h.p)} r={h.p < w.target ? 3.5 : 2.5} fill={h.p < w.target ? "var(--car)" : "var(--color-card)"} stroke="var(--car)" strokeWidth="1.5" />)}
        </svg>
        <figcaption className="mt-1 flex justify-between text-xs text-muted-foreground num">
          {w.hist.map((h) => <span key={h.d}>{h.d}<br /><span className="text-foreground">€{h.p}</span></span>)}
        </figcaption>
      </figure>
    </section>
  )
}

function Incident({ item }: { item: Item }) {
  const inc = item.incident!
  return (
    <section aria-labelledby="checks" className="flex flex-col gap-3">
      <SectionTitle id="checks" aside="by Ops, under its mandate">Checks</SectionTitle>
      <ul className="flex flex-col divide-y rounded-xl border bg-card">
        {inc.checks.map((c) => (
          <li key={c.text} className="flex items-start gap-3 px-4 py-2.5">
            {c.ok === true ? <CheckIcon aria-label="passed" className="mt-0.5 size-4 shrink-0 text-ok" /> : c.ok === false ? <XIcon aria-label="failed" className="mt-0.5 size-4 shrink-0 text-destructive" /> : <MinusIcon aria-label="note" className="mt-0.5 size-4 shrink-0 text-muted-foreground" />}
            <div className="min-w-0 flex-1"><div>{c.text}</div><div className={cn("text-xs text-muted-foreground [overflow-wrap:anywhere]", c.ok === null && "font-mono")}>{c.sub}</div></div>
            <span className="num shrink-0 text-xs text-muted-foreground">{c.t}</span>
          </li>
        ))}
      </ul>
      {inc.outcome && (
        <div className={cn("rounded-xl border p-4", inc.outcome.tone === "ok" ? "border-ok/30 bg-ok/5" : "bg-muted/40")}>
          <div className="font-medium">{inc.outcome.title}</div>
          <p className="text-muted-foreground [overflow-wrap:anywhere]">{inc.outcome.text}</p>
          {inc.outcome.checks.length > 0 && <div className="mt-2 flex flex-wrap gap-1.5">{inc.outcome.checks.map((c) => <span key={c} className="inline-flex items-center gap-1 rounded-md border bg-background px-2 py-0.5 text-xs"><CheckIcon className="size-3 text-ok" />{c}</span>)}</div>}
        </div>
      )}
    </section>
  )
}
