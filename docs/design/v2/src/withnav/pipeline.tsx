import { useEffect, useState } from "react"
import { ArrowCounterClockwiseIcon, PlayIcon, FloppyDiskIcon, CheckIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Checkbox } from "@/components/ui/checkbox"
import { Label as FieldLabel } from "@/components/ui/label"
import { Seg } from "@/components/seg"
import { cn } from "@/lib/utils"
import { useShell } from "@/shell/shell"
import { Label, Mono, Pill } from "./bits"
import { PIPE, REPLAY } from "./data"

const ACTION_TONE = { "wake Nav": "bad", remark: "accent", silent: "muted", wake: "bad" } as const

export function PipelineView() {
  const [trig, setTrig] = useState<"edit" | "conv">("edit")
  const [replayed, setReplayed] = useState(false)
  const { setTasks } = useShell()
  useEffect(() => setTasks([{ label: "Replay the trigger log", note: "Read-only: compares this pipeline with the last one.", steps: [{ ref: "Replay", action: "press" }] }]), [setTasks])
  const p = PIPE[trig]
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <header className="flex flex-wrap items-center gap-3 border-b px-4 py-3">
        <div className="min-w-0">
          <h1 className="font-heading text-lg font-semibold tracking-tight">Pipeline</h1>
          <Mono className="text-muted-foreground">rust-agent/.withnav/pipeline.toml</Mono>
        </div>
        <Seg label="Trigger set" value={trig} onChange={setTrig} options={[{ value: "edit", label: "Edit triggers" }, { value: "conv", label: "Conversation trigger" }]} />
        <div className="ml-auto flex gap-2">
          <Button size="sm" variant="ghost"><ArrowCounterClockwiseIcon /> Revert</Button>
          <Button size="sm" variant="outline" onClick={() => setReplayed(true)}><PlayIcon /> Replay</Button>
          <Button size="sm"><FloppyDiskIcon /> Save</Button>
        </div>
      </header>
      <div className="grid min-h-0 flex-1 overflow-auto @4xl:grid-cols-[13rem_minmax(0,1fr)_20rem] @4xl:overflow-hidden">
        <aside className="flex flex-col gap-5 border-b p-4 @4xl:overflow-auto @4xl:border-r @4xl:border-b-0">
          <section className="flex flex-col gap-2"><Label>Trigger events</Label>
            {["save", "idle", "diagnostic", "conversation"].map((e) => (
              <div key={e} className="flex items-center gap-2"><Checkbox id={`ev-${e}`} checked={(p.events as readonly string[]).includes(e)} aria-label={e} /><FieldLabel htmlFor={`ev-${e}`} className="font-mono text-[12px] font-normal">{e}</FieldLabel></div>
            ))}
          </section>
          <section className="flex flex-col gap-1.5"><Label>Pre-filters</Label>
            {p.filters.map(([k, v]) => <div key={k} className="flex items-baseline justify-between gap-2 text-[12px]"><Mono>{k}</Mono><span className={cn("num", v.startsWith("n/a") ? "text-muted-foreground" : "text-warn")}>{v}</span></div>)}
          </section>
          <section className="flex flex-col gap-1.5"><Label>State prompt</Label><Mono className="text-info">{p.prompt}</Mono><p className="text-xs text-muted-foreground">Includes the intent record, the last 6 turns and the changed hunks.</p></section>
        </aside>
        <main className="flex flex-col gap-5 p-4 @4xl:overflow-auto">
          <section className="flex flex-col gap-2"><Label>Questions · instinct, typed answers</Label>
            <div className="grid gap-2 @2xl:grid-cols-2">
              {p.questions.map(([n, type, prompt, needs]) => (
                <div key={n} className="flex flex-col gap-1.5 rounded-lg border bg-card p-3">
                  <div className="flex items-center gap-2"><Mono className="font-medium">{n}</Mono><Pill tone="info" className="ml-auto">{type}</Pill></div>
                  <p className="text-[13px]">{prompt}</p>
                  {needs && <span className="text-xs text-muted-foreground">guard: {needs}</span>}
                </div>
              ))}
            </div>
          </section>
          <section className="flex flex-col gap-2"><Label>Branches · first match wins</Label>
            <ol className="flex flex-col divide-y rounded-lg border bg-card">
              {p.branches.map(([cond, guard, th, action], i) => (
                <li key={i} className="grid grid-cols-[1.5rem_minmax(0,1fr)_7rem_6rem] items-center gap-3 px-3 py-2.5 max-[640px]:grid-cols-[1.5rem_minmax(0,1fr)_6rem]">
                  <span className="num text-muted-foreground">{i + 1}</span>
                  <span className="min-w-0"><Mono className="block [overflow-wrap:anywhere]">{cond}</Mono>{guard && <span className="text-xs text-muted-foreground">{guard}</span>}</span>
                  <span className="relative h-1.5 rounded-full bg-muted max-[640px]:hidden" aria-label={th ? `threshold ${th}` : "no threshold"}>
                    {th > 0 && <span className="absolute -top-1 h-3.5 w-0.5 rounded bg-foreground" style={{ left: `${th * 100}%` }} />}
                  </span>
                  <Pill tone={ACTION_TONE[action as keyof typeof ACTION_TONE]} className="justify-self-end">{action}</Pill>
                </li>
              ))}
            </ol>
          </section>
        </main>
        <aside className="flex flex-col gap-3 border-t p-4 @4xl:overflow-auto @4xl:border-t-0 @4xl:border-l">
          <Label>Replay · trigger log, today</Label>
          {!replayed ? (
            <div className="flex flex-col gap-2 rounded-lg border border-dashed p-3 text-[13px] text-muted-foreground">Replay runs the last 5 triggers through this pipeline and compares with what the previous one did.<Button size="sm" variant="outline" className="self-start" onClick={() => setReplayed(true)}><PlayIcon /> Replay</Button></div>
          ) : (
            <>
              <div className="grid grid-cols-2 gap-2 text-center">
                <div className="rounded-lg border bg-card p-2"><div className="num text-lg font-semibold">4</div><div className="text-[11px] text-muted-foreground">remarks before</div></div>
                <div className="rounded-lg border bg-card p-2"><div className="num text-lg font-semibold text-ok">2</div><div className="text-[11px] text-muted-foreground">remarks now</div></div>
              </div>
              <ul className="flex flex-col divide-y rounded-lg border bg-card text-[12px]">
                {REPLAY.map(([t, ev, file, ans, prev, now, verdict]) => (
                  <li key={t} className="flex flex-col gap-0.5 px-3 py-2">
                    <div className="flex items-center gap-2"><span className="num text-muted-foreground">{t}</span><Mono>{ev}</Mono>{file && <Mono className="text-info">{file}</Mono>}<span className={cn("ml-auto", verdict === "useful" ? "text-ok" : "text-destructive")}>{verdict}</span></div>
                    <div className="text-muted-foreground">{ans}</div>
                    <div className="flex items-center gap-1.5">{prev} → <Pill tone={ACTION_TONE[now as keyof typeof ACTION_TONE]}>{now}</Pill>{prev !== now && now === "silent" && verdict === "noise" && <CheckIcon className="size-3.5 text-ok" aria-label="fixes a noise remark" />}</div>
                  </li>
                ))}
              </ul>
              <p className="text-xs text-muted-foreground">Two remarks you marked noise would now stay silent; nothing you found useful is lost.</p>
            </>
          )}
        </aside>
      </div>
    </div>
  )
}
