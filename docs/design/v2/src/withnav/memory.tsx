import { useEffect, useMemo, useState } from "react"
import { MagnifyingGlassIcon, PushPinIcon, ArrowSquareOutIcon, CopyIcon, PencilSimpleIcon, ProhibitIcon, ArrowCounterClockwiseIcon, CrosshairSimpleIcon, GavelIcon, ListChecksIcon, HeartIcon, HardDrivesIcon, WarningIcon, BrainIcon, CheckCircleIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Switch } from "@/components/ui/switch"
import { Label as FieldLabel } from "@/components/ui/label"
import { Textarea } from "@/components/ui/textarea"
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group"
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select"
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import { toast } from "@/components/ui/toast"
import { cn } from "@/lib/utils"
import { useShell } from "@/shell/shell"
import { Label, Md, Mono, Pill } from "./bits"
import { MEM_NEEDS, type Authority, type Kind, type MemItem, type Scope } from "./data"
import { useNav } from "./store"

const KIND_ICON: Record<Kind, typeof GavelIcon> = { decision: GavelIcon, convention: ListChecksIcon, preference: HeartIcon, environment: HardDrivesIcon, pitfall: WarningIcon }
const AUTH_TONE: Record<Authority, "accent" | "ok" | "info" | "muted"> = { "captain said": "accent", "captain accepted": "ok", observed: "info", assumed: "muted" }

export function MemoryView() {
  const { mem, set, memNeeds, w } = useNav()
  const { setTasks, data } = useShell()
  const [q, setQ] = useState("")
  const [scopes, setScopes] = useState<string[]>([])
  const [kinds, setKinds] = useState<string[]>([])
  const [status, setStatus] = useState("active")
  const [pinned, setPinned] = useState(false)
  const [sel, setSel] = useState("mem_01JDA3Q")
  const [ask, setAsk] = useState<null | "edit" | "invalidate">(null)
  const items = useMemo(() => (data === "empty" ? [] : w(mem)), [data, mem, w])
  const list = items.filter((m) =>
    (status === "all" || m.status === status || (status === "active" && m.status === "superseded")) &&
    (!scopes.length || scopes.includes(m.scope)) && (!kinds.length || kinds.includes(m.kind)) && (!pinned || m.pinned) &&
    (!q || `${m.title} ${m.decision} ${m.quote}`.toLowerCase().includes(q.toLowerCase())))
  const cur = items.find((m) => m.id === sel)
  const needs = data === "empty" ? [] : MEM_NEEDS.filter((n) => !memNeeds[n.id])
  useEffect(() => setTasks([
    { label: "Find the Tailscale item", note: "Read-only: the agent filters the list.", steps: [{ ref: "Search memory", action: "setValue", args: ["tailscale"] }] },
    { label: "Accept a proposal", note: "Owner-only: proposals become memory only with your OK.", steps: [{ ref: `Accept — ${MEM_NEEDS[0].title}`, action: "press" }] },
  ]), [setTasks])

  const change = (id: string, patch: Partial<MemItem>, msg: string) => {
    const before = mem.find((m) => m.id === id)!
    set((s) => ({ mem: s.mem.map((m) => (m.id === id ? { ...m, ...patch } : m)) }))
    toast(msg, { action: { label: "Undo", onAction: () => set((s) => ({ mem: s.mem.map((m) => (m.id === id ? before : m)) })) } })
  }
  const answer = (id: string, a: "accepted" | "rejected", title: string) => {
    set((s) => ({ memNeeds: { ...s.memNeeds, [id]: a } }))
    toast(a === "accepted" ? `Remembered: “${title}”` : "Rejected. Nothing was stored.", { action: { label: "Undo", onAction: () => set((s) => ({ memNeeds: { ...s.memNeeds, [id]: undefined } })) } })
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <header className="flex flex-col gap-3 border-b px-4 py-3">
        <div className="flex flex-wrap items-center gap-3">
          <h1 className="font-heading text-lg font-semibold tracking-tight">Memory</h1>
          <div className="relative w-72 max-w-full"><MagnifyingGlassIcon className="absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground" /><Input aria-label="Search memory" placeholder="Title, decision or quote" value={q} onChange={(e) => setQ(e.target.value)} className="h-8 pl-8" /></div>
          <div className="ml-auto flex items-center gap-2"><Switch id="pinned" checked={pinned} onCheckedChange={setPinned} aria-label="Pinned only" /><FieldLabel htmlFor="pinned" className="font-normal text-muted-foreground">Pinned</FieldLabel></div>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <ToggleGroup multiple aria-label="Scope" value={scopes} onValueChange={(v) => setScopes(v as string[])} variant="outline" size="sm" spacing={0}>
            {(["global", "group", "project", "session"] as Scope[]).map((s) => <ToggleGroupItem key={s} value={s} className="h-7 px-2.5 text-xs">{s}</ToggleGroupItem>)}
          </ToggleGroup>
          <ToggleGroup multiple aria-label="Kind" value={kinds} onValueChange={(v) => setKinds(v as string[])} variant="outline" size="sm" spacing={0}>
            {(Object.keys(KIND_ICON) as Kind[]).map((k) => { const I = KIND_ICON[k]; return <ToggleGroupItem key={k} value={k} className="h-7 px-2.5 text-xs"><I />{k}</ToggleGroupItem> })}
          </ToggleGroup>
          <Select value={status} onValueChange={(v) => v && setStatus(String(v))}>
            <SelectTrigger size="sm" aria-label="Status" className="w-36"><SelectValue /></SelectTrigger>
            <SelectContent>{["active", "proposed", "superseded", "invalidated", "expired", "all"].map((s) => <SelectItem key={s} value={s}>{s}</SelectItem>)}</SelectContent>
          </Select>
        </div>
      </header>
      <div className="grid min-h-0 flex-1 overflow-auto @4xl:grid-cols-[minmax(0,1fr)_minmax(0,1.15fr)] @4xl:overflow-hidden">
        <div className="flex min-h-0 flex-col gap-5 p-4 @4xl:overflow-auto">
          <section aria-labelledby="mneeds" className="flex flex-col gap-2">
            <div className="flex items-baseline gap-2"><h2 id="mneeds" className="font-heading text-[15px] font-semibold">Needs you</h2><span className="num text-xs text-muted-foreground">{needs.length}</span><span className="ml-auto text-xs text-muted-foreground">at most 5, never a backlog</span></div>
            {needs.length === 0 ? (
              <p className="flex items-center gap-2 rounded-lg border border-dashed p-3 text-muted-foreground"><CheckCircleIcon className="text-ok" /> Nothing to review. Items you write with /remember are active at once.</p>
            ) : needs.map((n) => (
              <article key={n.id} aria-label={n.title} className="flex flex-col gap-2 rounded-lg border bg-card p-3">
                <div className="flex flex-wrap items-center gap-2 text-xs"><Pill tone="accent">{n.kind}</Pill><span className="text-muted-foreground">{n.scope}</span><span className="ml-auto text-muted-foreground">{n.expires}</span></div>
                {n.against && <div className="grid gap-2 @lg:grid-cols-2"><div className="rounded-md bg-muted/60 p-2 text-[13px]"><div className="text-[11px] text-muted-foreground">now</div>{n.against}</div><div className="rounded-md bg-tint/50 p-2 text-[13px]"><div className="text-[11px] text-muted-foreground">proposed</div>{n.title}</div></div>}
                {!n.against && <div className="font-medium"><Md text={n.title} /></div>}
                <blockquote className="border-l-2 pl-2.5 text-[13px] text-muted-foreground">“{n.quote}” <span className="text-xs">· {n.session}</span></blockquote>
                <div className="flex flex-wrap gap-1.5">
                  <Button size="sm" className="pressable" aria-label={`Accept — ${n.title}`} data-agent-confirm={`Stores “${n.title}” in memory, scoped to ${n.scope}`} onClick={() => answer(n.id, "accepted", n.title)}>Accept</Button>
                  <Button size="sm" variant="outline" className="pressable" aria-label={`Edit then accept — ${n.title}`}>Edit then accept</Button>
                  <Button size="sm" variant="ghost" className="pressable" aria-label={`Reject — ${n.title}`} onClick={() => answer(n.id, "rejected", n.title)}>Reject</Button>
                </div>
              </article>
            ))}
          </section>
          <section aria-label="Items" className="flex flex-col gap-1">
            {items.length === 0 && <Empty className="border"><EmptyHeader><EmptyMedia variant="icon"><BrainIcon /></EmptyMedia><EmptyTitle>No memory yet</EmptyTitle><EmptyDescription>Write <Mono>/remember</Mono> in a session. Nav may also propose items; they wait here for your wording.</EmptyDescription></EmptyHeader></Empty>}
            {items.length > 0 && list.length === 0 && <p className="p-3 text-muted-foreground">No item matches these filters.</p>}
            {list.map((m) => {
              const I = KIND_ICON[m.kind]
              return (
                <button key={m.id} type="button" aria-current={sel === m.id ? "true" : undefined} onClick={() => setSel(m.id)}
                  className={cn("flex items-start gap-3 rounded-lg px-3 py-2.5 text-left hover:bg-muted", sel === m.id && "bg-tint hover:bg-tint", (m.status === "superseded" || m.authority === "assumed" || m.status === "invalidated") && "opacity-60")}>
                  <I className="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-label={m.kind} />
                  <span className="min-w-0 flex-1">
                    <span className={cn("block [overflow-wrap:anywhere]", m.status === "superseded" && "line-through decoration-muted-foreground/60")}><Md text={m.title} /></span>
                    <span className="mt-1 flex flex-wrap items-center gap-1.5 text-[11px] text-muted-foreground">
                      <Pill tone="muted">{m.scope}{m.scopeName ? ` · ${m.scopeName}` : ""}</Pill><Pill tone={AUTH_TONE[m.authority]}>{m.authority}</Pill>
                      <span>v{m.versions[0].v} · {m.when} · {m.session}</span>{m.pinned && <PushPinIcon className="size-3" aria-label="pinned" />}
                      {m.status !== "active" && <Pill tone="warn">{m.status}</Pill>}
                    </span>
                  </span>
                  <span className="num shrink-0 text-[11px] text-muted-foreground" title="seen in sessions">{m.seen}</span>
                </button>
              )
            })}
          </section>
        </div>
        {cur && (
          <article aria-label="Item detail" className="flex min-h-0 flex-col gap-5 border-t p-4 @4xl:overflow-auto @4xl:border-t-0 @4xl:border-l @4xl:p-6">
            <header className="flex flex-col gap-2">
              <div className="flex flex-wrap items-center gap-2 text-xs"><Pill tone={AUTH_TONE[cur.authority]}>{cur.authority}</Pill><Pill tone="muted">{cur.scope}{cur.scopeName ? ` · ${cur.scopeName}` : ""}</Pill><span className="text-muted-foreground">{cur.kind} · horizon {cur.horizon}</span><Mono className="ml-auto text-muted-foreground">{cur.id}</Mono></div>
              <h2 className="font-heading text-xl font-semibold tracking-tight [overflow-wrap:anywhere]"><Md text={cur.title} /></h2>
            </header>
            <dl className="grid grid-cols-[5.5rem_1fr] gap-y-2 text-[13px]">
              <dt className="text-muted-foreground">Decision</dt><dd><Md text={cur.decision} /></dd>
              <dt className="text-muted-foreground">Why</dt><dd className={cn(!cur.why && "text-muted-foreground")}>{cur.why ?? "not stated"}</dd>
            </dl>
            <blockquote className="flex flex-col gap-1.5 rounded-lg border-l-2 border-primary bg-tint/30 px-3.5 py-2.5">
              <span className="font-mono text-[13px]">“{cur.quote}”</span>
              {cur.quoteSession !== "—" && <button type="button" className="flex w-fit items-center gap-1 text-xs text-accent-text hover:underline"><ArrowSquareOutIcon /> open in {cur.quoteSession}</button>}
            </blockquote>
            <div className="flex flex-wrap gap-1.5">
              <Button size="sm" variant="outline" onClick={() => setAsk("edit")}><PencilSimpleIcon /> Edit</Button>
              {cur.status === "invalidated"
                ? <Button size="sm" variant="outline" onClick={() => change(cur.id, { status: "active" }, "Restored as a new version.")}><ArrowCounterClockwiseIcon /> Restore</Button>
                : <Button size="sm" variant="outline" onClick={() => setAsk("invalidate")}><ProhibitIcon /> Invalidate</Button>}
              <Button size="sm" variant="outline"><CrosshairSimpleIcon /> Change scope</Button>
              <Button size="sm" variant="outline" aria-pressed={!!cur.pinned} onClick={() => change(cur.id, { pinned: !cur.pinned }, cur.pinned ? "Unpinned." : "Pinned: sent to Nav in every session of this scope.")}><PushPinIcon weight={cur.pinned ? "fill" : "regular"} /> {cur.pinned ? "Unpin" : "Pin"}</Button>
              <Button size="sm" variant="ghost" onClick={() => toast("Copied " + cur.id)}><CopyIcon /> Copy id</Button>
            </div>
            <Versions item={cur} />
            {cur.relations && <section className="flex flex-col gap-1.5"><Label>Relations</Label>{cur.relations.map((r) => { const t = items.find((m) => m.id === r.id); return <button key={r.id} type="button" onClick={() => setSel(r.id)} className="w-fit text-left text-[13px] hover:underline"><span className="text-muted-foreground">{r.kind}</span> <Md text={t?.title ?? r.id} /></button> })}</section>}
            {cur.seenBy && <section className="flex flex-col gap-1.5"><Label>Seen by · sent to Nav in</Label>{cur.seenBy.map((x) => <div key={x.session + x.turn} className="text-[13px]">{x.session} · {x.turn} <span className="text-muted-foreground">— {x.why}</span></div>)}</section>}
            <p className="text-xs text-muted-foreground">Memory informs Nav. It never authorizes a call.</p>
          </article>
        )}
      </div>
      <ReasonDialog kind={ask} onClose={() => setAsk(null)} onDone={(reason) => { if (cur) change(cur.id, ask === "invalidate" ? { status: "invalidated" } : {}, ask === "invalidate" ? `Invalidated: ${reason || "no reason"}` : "Saved as a new version."); setAsk(null) }} />
    </div>
  )
}

function Versions({ item }: { item: MemItem }) {
  const [pick, setPick] = useState<number[]>([])
  const toggle = (v: number) => setPick((p) => (p.includes(v) ? p.filter((x) => x !== v) : [...p, v].slice(-2)))
  const [a, b] = pick.length === 2 ? pick.map((v) => item.versions.find((x) => x.v === v)!).sort((x, y) => x.v - y.v) : []
  return (
    <section className="flex flex-col gap-2">
      <div className="flex items-baseline"><Label>Versions</Label>{item.versions.length > 1 && <span className="ml-auto text-xs text-muted-foreground">pick two to compare</span>}</div>
      <ol className="relative flex flex-col gap-3 border-l pl-4">
        {item.versions.map((v) => (
          <li key={v.v} className="relative">
            <span aria-hidden className={cn("absolute top-1.5 -left-[21px] size-2.5 rounded-full border-2 border-background", v.change === "invalidated" ? "bg-destructive" : "bg-primary")} />
            <label className="flex cursor-pointer items-start gap-2">
              {item.versions.length > 1 && <input type="checkbox" className="mt-1 accent-[var(--color-primary)]" checked={pick.includes(v.v)} onChange={() => toggle(v.v)} aria-label={`Compare version ${v.v}`} />}
              <span className="flex flex-col text-[13px]">
                <span><b className="font-medium">v{v.v} · {v.change}</b> <span className="text-muted-foreground">by {v.by}</span></span>
                <span className="text-xs text-muted-foreground">{v.when} · {v.session}{v.reason !== "—" && ` · ${v.reason}`}</span>
              </span>
            </label>
          </li>
        ))}
      </ol>
      {a && b && (
        <pre className="rounded-md bg-code py-2 font-mono text-[12px] whitespace-pre-wrap text-code-foreground">
          <div className="bg-destructive/10 px-3 text-destructive">- v{a.v}: {a.text}</div><div className="bg-ok/10 px-3 text-ok">+ v{b.v}: {b.text}</div>
        </pre>
      )}
    </section>
  )
}

function ReasonDialog({ kind, onClose, onDone }: { kind: null | "edit" | "invalidate"; onClose: () => void; onDone: (r: string) => void }) {
  const [r, setR] = useState("")
  return (
    <Dialog open={!!kind} onOpenChange={(o) => !o && onClose()}>
      <DialogContent>
        <DialogHeader><DialogTitle>{kind === "edit" ? "Edit as a new version" : "Invalidate this item"}</DialogTitle><DialogDescription>Nothing is overwritten: the change is a new dated version, and history stays one click away.</DialogDescription></DialogHeader>
        <Textarea aria-label="Reason" placeholder="Reason (shown in the history)" value={r} onChange={(e) => setR(e.target.value)} />
        <DialogFooter><Button variant="ghost" onClick={onClose}>Cancel</Button><Button onClick={() => { onDone(r); setR("") }}>{kind === "edit" ? "Save version" : "Invalidate"}</Button></DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
