import { useEffect, useState } from "react"
import { CheckIcon, MagnifyingGlassIcon, PlugsConnectedIcon, ArrowClockwiseIcon, PlusIcon, ShieldCheckIcon, CaretRightIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Slider } from "@/components/ui/slider"
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table"
import { Seg } from "@/components/seg"
import { toast } from "@/components/ui/toast"
import { cn } from "@/lib/utils"
import { useShell } from "@/shell/shell"
import { CrewName, Label, Mono, Pill } from "./bits"
import { AGENTS, LAYERS, MODELS, modelName } from "./data"

type Sec = "gateways" | "layers" | "permissions" | "subagents" | "appearance"
const SECS: { id: Sec; label: string; sum: string }[] = [
  { id: "gateways", label: "Gateways", sum: "2 · omniroute, inception" },
  { id: "layers", label: "Layers", sum: "4 · default agent build" },
  { id: "permissions", label: "Permissions", sum: "review on · 1 scratch dir" },
  { id: "subagents", label: "Subagents", sum: "up to 4 · watchdog 5 min" },
  { id: "appearance", label: "Appearance", sum: "Tide dark" },
]

export function SettingsView() {
  const [sec, setSec] = useState<Sec>("layers")
  const { setTasks } = useShell()
  useEffect(() => setTasks([{ label: "Raise the subagent limit to 6", note: "Settings write config.json at once; an agent may only change them with you watching.", steps: [{ ref: "Subagents per session", action: "setValue", args: [6] }] }]), [setTasks])
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <header className="flex flex-wrap items-center gap-3 border-b px-4 py-2.5">
        <h1 className="font-heading text-lg font-semibold tracking-tight">Settings</h1>
        <div className="relative w-64 max-w-full"><MagnifyingGlassIcon className="absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground" /><Input aria-label="Search settings" placeholder="Search settings" className="h-8 pl-8" /></div>
        <span role="status" className="ml-auto flex items-center gap-1 text-xs text-muted-foreground"><CheckIcon className="text-ok" /> Saved · <Mono>~/.config/withnav/config.json</Mono></span>
      </header>
      <div className="grid min-h-0 flex-1 @3xl:grid-cols-[14rem_minmax(0,1fr)]">
        <nav aria-label="Settings sections" className="flex gap-1 overflow-auto border-b p-2 @3xl:flex-col @3xl:border-r @3xl:border-b-0">
          {SECS.map((s) => (
            <button key={s.id} type="button" aria-current={sec === s.id ? "page" : undefined} onClick={() => setSec(s.id)} className={cn("flex shrink-0 flex-col rounded-md px-3 py-2 text-left hover:bg-muted", sec === s.id && "bg-tint hover:bg-tint")}>
              <span className={cn("font-medium", sec === s.id && "text-accent-text")}>{s.label}</span><span className="hidden text-xs text-muted-foreground @3xl:block">{s.sum}</span>
            </button>
          ))}
          <div className="mt-auto hidden flex-col gap-0.5 p-3 font-mono text-[11px] text-muted-foreground @3xl:flex"><span>config.json</span><span>models.json</span></div>
        </nav>
        <div className="min-h-0 overflow-auto p-4 @3xl:p-6">
          <div className="mx-auto flex max-w-4xl flex-col gap-6">
            {sec === "gateways" && <Gateways />}{sec === "layers" && <Layers />}{sec === "permissions" && <Permissions />}{sec === "subagents" && <Subagents />}{sec === "appearance" && <Appearance />}
          </div>
        </div>
      </div>
    </div>
  )
}

function Head({ title, file, children }: { title: string; file: string; children: React.ReactNode }) {
  return <div className="flex flex-col gap-1"><div className="flex flex-wrap items-baseline gap-2"><h2 className="font-heading text-xl font-semibold tracking-tight">{title}</h2><Mono className="text-muted-foreground">{file}</Mono></div><p className="max-w-prose text-muted-foreground">{children}</p></div>
}

function Gateways() {
  const [gw, setGw] = useState("omniroute")
  const models = MODELS.filter((m) => m.gw === gw)
  return (
    <>
      <Head title="Gateways" file="models.json → providers">The catalogue of models. Which model does what is set in Layers.</Head>
      <div className="grid gap-3 @2xl:grid-cols-2">
        {[["omniroute", "https://omni.tail-net.ts.net/v1", 7, true], ["inception", "https://api.inceptionlabs.ai/v1", 1, true]].map(([n, url, used, ok]) => (
          <button key={n as string} type="button" onClick={() => setGw(n as string)} className={cn("flex flex-col gap-1 rounded-lg border bg-card p-3 text-left hover:bg-muted/50", gw === n && "border-primary")}>
            <span className="flex items-center gap-2 font-medium"><span className={cn("size-2 rounded-full", ok ? "bg-ok" : "bg-destructive")} />{n as string}<span className="ml-auto text-xs font-normal text-muted-foreground">used by {used as number}</span></span>
            <Mono className="truncate text-muted-foreground">{url as string}</Mono>
          </button>
        ))}
      </div>
      <section className="flex flex-col gap-3 rounded-lg border bg-card p-4">
        <dl className="grid grid-cols-[10rem_1fr] gap-y-2 text-[13px]">
          <dt className="text-muted-foreground">API key env</dt><dd><Mono>{gw === "omniroute" ? "OMNIROUTE_API_KEY" : "INCEPTION_API_KEY"}</Mono> <span className="text-xs text-muted-foreground">· from the environment, never shown</span></dd>
          <dt className="text-muted-foreground">Catalog</dt><dd>openai-compatible <Mono>/models</Mono></dd>
          <dt className="text-muted-foreground">Timeouts</dt><dd className="num">connect 5 000 ms · request 120 000 ms <span className="text-xs text-muted-foreground">(instinct ignores it: 2 s)</span></dd>
        </dl>
        <div className="flex gap-2"><Button size="sm" variant="outline" onClick={() => toast.success("omniroute answered in 84 ms")}><PlugsConnectedIcon /> Test connection</Button><Button size="sm" variant="outline"><ArrowClockwiseIcon /> Refresh catalog</Button><Button size="sm" variant="ghost" className="ml-auto"><PlusIcon /> Add gateway</Button></div>
      </section>
      <section className="flex flex-col gap-2"><Label>Catalogue · grouped by provider</Label>
        <Table><TableHeader><TableRow><TableHead>Model</TableHead><TableHead>API</TableHead><TableHead>Context</TableHead><TableHead>Variants</TableHead></TableRow></TableHeader>
          <TableBody>{models.map((m) => <TableRow key={modelName(m)}><TableCell><Mono>{modelName(m)}</Mono></TableCell><TableCell><Pill tone="info">{m.api}</Pill></TableCell><TableCell className="num">{m.ctx}</TableCell><TableCell className="text-muted-foreground">{m.vars.join(" · ") || "—"}</TableCell></TableRow>)}</TableBody>
        </Table>
      </section>
    </>
  )
}

function Layers() {
  const [layer, setLayer] = useState<string>("cognition")
  const [agent, setAgent] = useState("build")
  const [meta, setMeta] = useState("low")
  const a = AGENTS.find((x) => x.name === agent)!
  const [variant, setVariant] = useState(a.variant)
  useEffect(() => setVariant(a.variant), [a])
  const m = MODELS.find((x) => modelName(x) === a.model)!
  return (
    <>
      <Head title="Layers" file="config.json → layers, agents, default_agent">Reflex, Instinct and Metacognition each have exactly one model. The Cognition runs agents, each with its own model.</Head>
      <div className="grid gap-2 @2xl:grid-cols-4">
        {LAYERS.map((l) => (
          <button key={l.id} type="button" aria-pressed={layer === l.id} onClick={() => setLayer(l.id)} className={cn("flex flex-col gap-1 rounded-lg border bg-card p-3 text-left hover:bg-muted/50", layer === l.id && "border-primary bg-tint/40")}>
            <span className="flex items-center gap-2"><span className="font-medium">{l.name}</span><Pill tone="info" className="ml-auto">{l.api}</Pill></span>
            <Mono className="truncate text-[11px] text-muted-foreground" >{l.model.split("/").pop()}</Mono>
          </button>
        ))}
      </div>
      {layer !== "cognition" ? (() => {
        const l = LAYERS.find((x) => x.id === layer)!
        return (
          <section className="flex flex-col gap-3 rounded-lg border bg-card p-4">
            <p className="text-muted-foreground">{l.note}</p>
            <dl className="grid grid-cols-[8rem_1fr] gap-y-2 text-[13px]"><dt className="text-muted-foreground">Model</dt><dd><Mono>{l.model}</Mono></dd><dt className="text-muted-foreground">API</dt><dd>{l.api} <span className="text-xs text-muted-foreground">· locked to the layer</span></dd><dt className="text-muted-foreground">Key</dt><dd><Mono>config.json → layers.{l.id}</Mono></dd></dl>
            {l.id === "metacognition" && <div className="flex items-center gap-2"><span className="text-[13px] text-muted-foreground">Variant</span><Seg label="Metacognition variant" value={meta} onChange={setMeta} options={[{ value: "low", label: "low · default" }, { value: "high", label: "high" }]} /></div>}
            {l.id === "reflex" && <p className="text-xs text-muted-foreground">Editors: VS Code connected · Zed, IntelliJ planned.</p>}
          </section>
        )
      })() : (
        <section className="flex flex-col gap-3">
          <div className="flex items-center gap-2 text-[13px]"><span className="text-muted-foreground">Default agent</span><Seg label="Default agent" value="build" onChange={() => {}} options={[{ value: "build", label: "build" }, { value: "plan", label: "plan" }, { value: "sondeur", label: "sondeur" }]} /></div>
          <Table>
            <TableHeader><TableRow><TableHead>Agent</TableHead><TableHead>Mode</TableHead><TableHead>Model</TableHead><TableHead>Variant</TableHead></TableRow></TableHeader>
            <TableBody>{AGENTS.map((x) => (
              <TableRow key={x.name} data-state={agent === x.name ? "selected" : undefined} onClick={() => setAgent(x.name)} className="cursor-pointer">
                <TableCell><CrewName id={x.name} /></TableCell><TableCell className="text-muted-foreground">{x.mode}</TableCell><TableCell><Mono className="text-[11px]">{x.model}</Mono></TableCell><TableCell>{x.variant}</TableCell>
              </TableRow>
            ))}</TableBody>
          </Table>
          <div className="flex flex-col gap-3 rounded-lg border bg-card p-4">
            <div className="flex items-center gap-2"><CrewName id={a.name} /><span className="text-xs text-muted-foreground">· {a.mode} · {a.file}</span></div>
            <div className="text-[13px]"><Mono>{a.model}</Mono><p className="text-xs text-muted-foreground">Saved in <Mono>config.json → agents.{a.name}.model</Mono>; wins over a <Mono>model:</Mono> line in {a.name}.md.</p></div>
            {m.vars.length > 0 && <div className="flex items-center gap-2"><span className="text-[13px] text-muted-foreground">Variant</span><Seg label={`Variant for ${a.name}`} value={m.vars.includes(variant) ? variant : m.vars[0]} onChange={(v) => { setVariant(v); toast(`agents.${a.name}.variant = ${v}`, { description: "Saved to config.json" }) }} options={m.vars.map((v) => ({ value: v, label: v }))} /></div>}
          </div>
          <details className="group rounded-lg border bg-card">
            <summary className="flex cursor-pointer list-none items-center gap-2 p-3 text-[13px] font-medium"><CaretRightIcon className="size-3.5 transition-transform group-open:rotate-90" />Catalogue · chat models, grouped gateway › provider</summary>
            <ul className="flex flex-col border-t p-2">{MODELS.filter((x) => x.api === "chat").map((x) => <li key={modelName(x)}><button type="button" className={cn("flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left hover:bg-muted", modelName(x) === a.model && "bg-tint")}><Mono className="flex-1">{modelName(x)}</Mono><span className="text-xs text-muted-foreground">{x.ctx}</span></button></li>)}</ul>
          </details>
        </section>
      )}
    </>
  )
}

function Permissions() {
  const steps = [
    ["Rules", "A deny rule stops the call. Credentials and WithNav’s own configuration always need you.", "nav permissions"],
    ["Permission flow", "Instinct judges whether you asked for the call, or whether it is safe. Metacognition reviews risky calls in parallel with you and can only allow once, or wait.", "guard-mutations"],
    ["Captain", "You answer Once, Always for a folder or a command, or Reject. Your answer always wins.", ""],
  ]
  return (
    <>
      <Head title="Permissions" file="config.json → permissions">How a call is decided (ADR 0015). Rules are managed with <Mono>nav permissions</Mono>.</Head>
      <ol className="grid gap-3 @2xl:grid-cols-3">
        {steps.map(([t, d, k], i) => (
          <li key={t} className="flex flex-col gap-1.5 rounded-lg border bg-card p-4">
            <span className="flex items-center gap-2"><span className="num flex size-6 items-center justify-center rounded-full bg-tint text-xs text-accent-text">{i + 1}</span><span className="font-medium">{t}</span></span>
            <p className="text-[13px] text-muted-foreground">{d}</p>{k && <Mono className="text-info">{k}</Mono>}
          </li>
        ))}
      </ol>
      <section className="flex flex-col gap-2 rounded-lg border bg-card p-4">
        <Label>Scratch dirs · permissions.scratch_dirs</Label>
        <p className="text-xs text-muted-foreground">Absolute paths where agents may write without asking. Empty turns it off.</p>
        <div className="flex items-center gap-2"><Input aria-label="Scratch dir 1" defaultValue="/tmp/withnav" className="h-8 max-w-sm font-mono text-[12px]" /><Button size="sm" variant="ghost">Remove</Button></div>
        <div className="flex gap-2"><Button size="sm" variant="outline"><PlusIcon /> Add a folder</Button><Button size="sm" variant="ghost">Reset to default</Button></div>
      </section>
      <p className="flex items-center gap-1.5 text-xs text-muted-foreground"><ShieldCheckIcon /> Memory never authorizes anything: it informs Nav, it is never a permission.</p>
    </>
  )
}

function Subagents() {
  const [n, setN] = useState(4)
  const [wd, setWd] = useState("300")
  return (
    <>
      <Head title="Subagents" file="config.json → subagents, agent">How many subagents run at once, and how often the watchdog looks.</Head>
      <section className="flex flex-col gap-3 rounded-lg border bg-card p-4">
        <div className="flex items-baseline gap-2"><span className="font-medium">Subagents per session</span><span className="num ml-auto text-lg font-semibold">{n}</span></div>
        <Slider aria-label="Subagents per session" min={1} max={64} value={[n]} onValueChange={(v) => setN(Array.isArray(v) ? v[0] : (v as number))} />
        <div className="flex flex-wrap gap-1" aria-hidden>{Array.from({ length: Math.min(n, 32) }, (_, i) => <span key={i} className={cn("h-2.5 w-5 rounded-sm", i < 2 ? "bg-sub" : "bg-muted")} />)}{n > 32 && <span className="text-xs text-muted-foreground">+{n - 32}</span>}</div>
        <p className="text-xs text-muted-foreground">2 slots in use now (Vigie, Lux). Default 4.</p>
      </section>
      <section className="flex flex-col gap-3 rounded-lg border bg-card p-4">
        <span className="font-medium">Watchdog interval</span>
        <Seg label="Watchdog interval" value={wd} onChange={setWd} options={[["0", "Off"], ["60", "1 min"], ["300", "5 min"], ["900", "15 min"], ["3600", "1 h"]].map(([v, l]) => ({ value: v, label: l }))} />
        <p className="text-xs text-muted-foreground">Applies to <Mono>subagents.watchdog_interval_secs</Mono> and <Mono>agent.watchdog_interval_secs</Mono>. 0 disables.</p>
      </section>
    </>
  )
}

function Appearance() {
  const T = [["ayu", "#0b0e14", "#e6b450"], ["nord", "#2e3440", "#88c0d0"], ["tide", "#061115", "#5ecbcb"], ["moss", "#0b100c", "#75d78d"]]
  return (
    <>
      <Head title="Appearance" file="config.json → tui.theme">One theme for the TUI, the web UI and the VS Code webview. Use the bar above to try them here.</Head>
      <div className="grid gap-3 @2xl:grid-cols-4">
        {T.map(([n, bg, ac]) => (
          <div key={n} className="flex flex-col gap-2 rounded-lg border bg-card p-3">
            <div className="flex h-16 flex-col gap-1.5 rounded-md p-2" style={{ background: bg }}><span className="h-1.5 w-1/2 rounded" style={{ background: ac }} /><span className="h-1.5 w-3/4 rounded bg-white/30" /><span className="h-1.5 w-2/3 rounded bg-white/20" /></div>
            <span className="capitalize">{n}</span><span className="text-xs text-muted-foreground">dark · light</span>
          </div>
        ))}
      </div>
    </>
  )
}
