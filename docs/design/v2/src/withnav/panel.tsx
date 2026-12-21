import { CheckIcon, XIcon, MinusIcon, ArrowRightIcon } from "@phosphor-icons/react"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip"
import { cn } from "@/lib/utils"
import { useShell } from "@/shell/shell"
import { CrewName, Label, Md, Mono, Pill } from "./bits"
import { AGENTS, MEMORY } from "./data"
import { useNav } from "./store"

const CRITERIA = [
  { text: "Config::load keeps its signature", state: "supported" as const, evidence: "src/config.rs:42 unchanged since turn 9" },
  { text: "Windows CI passes", state: "contradicted" as const, evidence: "cargo test exited 101 on windows-latest" },
  { text: "Parser handles 10 MB files under 200 ms", state: "unchecked" as const, evidence: "" },
]

export function RightPanel({ className }: { className?: string }) {
  const { panel, set } = useNav()
  return (
    <aside aria-label="Session details" className={cn("flex min-h-0 flex-col border-l bg-sidebar", className)}>
      <Tabs value={panel} onValueChange={(v) => set({ panel: v as typeof panel })} className="min-h-0 flex-1">
        <TabsList variant="line" aria-label="Details" className="w-full justify-start gap-0 border-b px-2">
          {[["session", "Session"], ["intent", "Intent"], ["crew", "Crew"], ["ext", "Extensions"], ["config", "Config"]].map(([k, l]) => <TabsTrigger key={k} value={k} className="px-2 text-xs">{l}</TabsTrigger>)}
        </TabsList>
        <div className="min-h-0 flex-1 overflow-auto p-4">
          <TabsContent value="session" className="flex flex-col gap-6"><Goal /><Ledger /><MemoryUsed /></TabsContent>
          <TabsContent value="intent" className="flex flex-col gap-5"><Intent /></TabsContent>
          <TabsContent value="crew" className="flex flex-col gap-5"><CrewTab /></TabsContent>
          <TabsContent value="ext" className="flex flex-col gap-5"><Ext /></TabsContent>
          <TabsContent value="config" className="flex flex-col gap-5"><Config /></TabsContent>
        </div>
      </Tabs>
    </aside>
  )
}

function Goal() {
  return (
    <section className="flex flex-col gap-2">
      <div className="flex items-center gap-2"><Label>Goal</Label><Pill tone="ok">active</Pill><span className="ml-auto text-[11px] text-muted-foreground">revision 3</span></div>
      <p className="line-clamp-3 text-[13px]">Replace the TOML parser with an incremental one, keep <Mono>Config::load</Mono> stable, and keep CI green on all three platforms.</p>
      <ul className="flex flex-col gap-1.5">
        {CRITERIA.map((c) => (
          <li key={c.text} className="flex items-start gap-2 text-[13px]">
            {c.state === "supported" ? <CheckIcon className="mt-0.5 size-3.5 shrink-0 text-ok" aria-label="supported" /> : c.state === "contradicted" ? <XIcon className="mt-0.5 size-3.5 shrink-0 text-destructive" aria-label="contradicted" /> : <MinusIcon className="mt-0.5 size-3.5 shrink-0 text-muted-foreground" aria-label="not checked" />}
            {c.evidence ? (
              <Tooltip><TooltipTrigger render={<span className={cn("cursor-help underline decoration-dotted decoration-border underline-offset-4", c.state === "contradicted" && "text-destructive")} />}>{c.text}</TooltipTrigger><TooltipContent>{c.evidence}</TooltipContent></Tooltip>
            ) : <span className="text-muted-foreground">{c.text} · not checked</span>}
          </li>
        ))}
      </ul>
      <p className="text-[11px] text-muted-foreground" title="Today, 14:44">last checked 8 min ago</p>
    </section>
  )
}
function Ledger() {
  return (
    <section className="flex flex-col gap-2">
      <Label>Ledger</Label>
      <dl className="grid grid-cols-[7rem_1fr] gap-x-3 gap-y-1.5 text-[13px]">
        <dt className="text-muted-foreground">Turns</dt><dd className="num">14</dd>
        <dt className="text-muted-foreground">Files changed</dt><dd><span className="num">3</span> · <Mono className="text-info">incr.rs, mod.rs, config.rs</Mono></dd>
        <dt className="text-muted-foreground">Repeated failures</dt><dd><span className="num">2</span> · <Mono>cargo test</Mono> exit 101 (×2)</dd>
        <dt className="text-muted-foreground">Open questions</dt><dd>1 · tokenizer choice</dd>
      </dl>
    </section>
  )
}
function MemoryUsed() {
  const { setScreen } = useShell()
  const used = MEMORY.filter((m) => ["mem_01JDC5H", "mem_01JDA3Q", "mem_01JDC2F", "mem_01JDB7T"].includes(m.id))
  return (
    <section className="flex flex-col gap-2">
      <div className="flex items-center"><Label>Memory sent this turn</Label><button type="button" className="ml-auto text-xs text-accent-text hover:underline" onClick={() => setScreen("memory")}>Memory <ArrowRightIcon className="inline size-3" /></button></div>
      <ul className="flex flex-col gap-1.5">
        {used.map((m) => (
          <li key={m.id} className="flex items-start gap-2 text-[13px]">
            <Tooltip><TooltipTrigger render={<span className="min-w-0 flex-1 cursor-help" />}><Md text={m.title} /></TooltipTrigger><TooltipContent>Picked by {m.scope === "session" ? "scope: this session" : m.pinned ? "pin" : `scope: ${m.scope} ${m.scopeName ?? ""}`}</TooltipContent></Tooltip>
            <Pill tone={m.authority === "observed" ? "info" : m.authority === "assumed" ? "muted" : "accent"}>{m.authority}</Pill>
          </li>
        ))}
      </ul>
    </section>
  )
}
function Intent() {
  const pts = [0.22, 0.3, 0.28, 0.41, 0.52, 0.49, 0.61, 0.7, 0.86]
  const W = 300, H = 80, y = (v: number) => H - 6 - v * (H - 12), x = (i: number) => 4 + (i * (W - 8)) / (pts.length - 1)
  return (
    <>
      <section className="flex flex-col gap-1.5">
        <Label>Intent record · <Mono>.withnav/intent.md</Mono></Label>
        <div className="flex flex-col gap-2 rounded-lg border bg-card p-3 text-[13px]">
          <div><div className="text-xs text-muted-foreground">intent</div>Incremental TOML parser, public API unchanged.</div>
          <div><div className="text-xs text-muted-foreground">plan</div>1. map call sites (Vigie) · 2. IncrParser beside the old one · 3. switch callers · 4. bench.</div>
          <div><div className="text-xs text-muted-foreground">decisions</div>Keep <Mono>Config::load(p)</Mono>; add <Mono>load_incremental</Mono>.</div>
        </div>
      </section>
      <section className="flex flex-col gap-1.5">
        <div className="flex items-baseline"><Label>Drift</Label><span className="num ml-auto text-sm font-medium text-destructive">0.86</span></div>
        <svg viewBox={`0 0 ${W} ${H}`} className="h-20 w-full" role="img" aria-label="Drift over the last 9 checks; wake threshold 0.80">
          <line x1="0" x2={W} y1={y(0.8)} y2={y(0.8)} stroke="var(--color-destructive)" strokeDasharray="3 3" opacity=".6" />
          <text x={W - 2} y={y(0.8) - 3} textAnchor="end" fontSize="9" fill="var(--color-muted-foreground)">wake 0.80</text>
          <polyline points={pts.map((p, i) => `${x(i)},${y(p)}`).join(" ")} fill="none" stroke="var(--color-primary)" strokeWidth="1.8" strokeLinejoin="round" />
          <circle cx={x(pts.length - 1)} cy={y(0.86)} r="3" fill="var(--color-destructive)" />
        </svg>
      </section>
    </>
  )
}
function CrewTab() {
  const { agent } = useNav()
  return (
    <>
      <section className="flex flex-col gap-2">
        <Label>Agents</Label>
        {AGENTS.slice(0, 2).map((a) => (
          <div key={a.name} className="flex items-center gap-2 text-[13px]"><CrewName id={a.name} />{a.name === agent && <Pill tone="accent">active</Pill>}<span className="ml-auto truncate font-mono text-[11px] text-muted-foreground">{a.model.split("/").pop()} · {a.variant}</span></div>
        ))}
      </section>
      <section className="flex flex-col gap-2">
        <Label>Subagents</Label>
        {[["vigie", "running · 0:42"], ["lux", "idle"], ["mousse", "idle"]].map(([n, s]) => (
          <div key={n} className="flex items-center gap-2 text-[13px]"><CrewName id={n} /><span className={cn("ml-auto text-xs", s.startsWith("running") ? "text-sub" : "text-muted-foreground")}>{s}</span></div>
        ))}
      </section>
      <section className="flex flex-col gap-1.5">
        <Label>Agent files · <Mono>.withnav/agents/*.md</Mono></Label>
        {AGENTS.filter((a) => a.file !== "built in").map((a) => <div key={a.name} className="truncate font-mono text-[11px] text-muted-foreground">{a.file}</div>)}
      </section>
    </>
  )
}
function Ext() {
  return (
    <>
      <section className="flex flex-col gap-1.5"><Label>Skills</Label>{["rust-clippy", "git-commit", "write-adr"].map((s) => <div key={s} className="font-mono text-[12px]">{s}</div>)}</section>
      <section className="flex flex-col gap-1.5"><Label>MCP servers</Label>
        {[["github", true], ["contextd", true], ["tailscale", false]].map(([n, ok]) => <div key={n as string} className="flex items-center gap-2 text-[13px]"><span className={cn("size-2 rounded-full", ok ? "bg-ok" : "bg-destructive")} />{n as string}<span className="ml-auto text-xs text-muted-foreground">{ok ? "connected" : "not reachable"}</span></div>)}
        <p className="text-[11px] text-muted-foreground">A conversation keeps the tools it started with; restart the server after editing the mcp section of config.json.</p>
      </section>
      <section className="flex flex-col gap-1.5"><Label>Plugins · JSON-RPC over stdio</Label><div className="text-[13px]">notify-desktop <span className="text-xs text-muted-foreground">· hooks turn.end, permission.requested</span></div></section>
    </>
  )
}
function Config() {
  return (
    <>
      <section className="flex flex-col gap-1.5"><Label>Permissions</Label>
        <dl className="grid grid-cols-[6rem_1fr] gap-y-1 text-[13px]"><dt className="text-muted-foreground">read, glob</dt><dd>allow</dd><dt className="text-muted-foreground">edit, write</dt><dd>ask · review on</dd><dt className="text-muted-foreground">bash</dt><dd>ask · review on</dd><dt className="text-muted-foreground">scratch</dt><dd className="font-mono text-[12px]">/tmp/withnav</dd></dl>
      </section>
      <section className="flex flex-col gap-1.5"><Label>Pipeline timings</Label><div className="text-[13px]">cooldown 45 s · min_changed_lines 3 · conversation 30 s</div></section>
    </>
  )
}
