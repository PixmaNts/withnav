import { CaretRightIcon, ArrowCounterClockwiseIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Seg } from "@/components/seg"
import { cn } from "@/lib/utils"
import { AGENTS, MODELS, modelName, type Model } from "./data"
import { useNav } from "./store"

// Session override for the current agent. Never writes config.json. Grouped gateway › provider, collapsible (native <details>).
export function ModelPicker() {
  const { agent, override, set } = useNav()
  const cfg = AGENTS.find((a) => a.name === agent)!
  const cur = override[agent] ?? { model: cfg.model, variant: cfg.variant }
  const isOv = !!override[agent] && (override[agent]!.model !== cfg.model || override[agent]!.variant !== cfg.variant)
  const chat = MODELS.filter((m) => m.api === "chat")
  const curM = MODELS.find((m) => modelName(m) === cur.model)!
  const pick = (m: Model) => set((s) => ({ override: { ...s.override, [agent]: { model: modelName(m), variant: m.vars.includes(cur.variant) ? cur.variant : m.vars[0] ?? "" } } }))
  const usedBy = (m: Model) => AGENTS.filter((a) => a.model === modelName(m)).map((a) => a.name).join(", ")
  return (
    <div className="flex w-[min(92vw,30rem)] flex-col">
      <div className="flex items-center gap-2 border-b p-3">
        <Seg label="Agent" value={agent} onChange={(a) => set({ agent: a })} options={[{ value: "build", label: "build" }, { value: "plan", label: "plan" }]} />
        <span className="text-xs text-muted-foreground">model for this session</span>
      </div>
      <div className="max-h-80 overflow-auto p-1.5">
        {[...new Set(chat.map((m) => m.gw))].map((gw) => (
          <details key={gw} open className="group/gw">
            <summary className="flex cursor-pointer list-none items-center gap-1.5 rounded px-2 py-1 text-xs font-medium text-muted-foreground hover:bg-muted">
              <CaretRightIcon className="size-3 transition-transform group-open/gw:rotate-90" aria-hidden />{gw}<span className="num ml-auto">{chat.filter((m) => m.gw === gw).length}</span>
            </summary>
            {[...new Set(chat.filter((m) => m.gw === gw).map((m) => m.pv))].map((pv) => (
              <details key={pv} open className="group/pv ml-3">
                <summary className="flex cursor-pointer list-none items-center gap-1.5 rounded px-2 py-1 text-xs text-muted-foreground hover:bg-muted">
                  <CaretRightIcon className="size-3 transition-transform group-open/pv:rotate-90" aria-hidden />{pv}
                </summary>
                <div className="ml-3 flex flex-col">
                  {chat.filter((m) => m.gw === gw && m.pv === pv).map((m) => {
                    const on = modelName(m) === cur.model
                    return (
                      <Button key={m.id + pv} variant="ghost" size="sm" aria-pressed={on} aria-label={`Use ${modelName(m)}`} onClick={() => pick(m)}
                        className={cn("h-auto justify-start gap-2 py-1.5 text-left font-normal", on && "bg-tint")}>
                        <span aria-hidden className={cn("size-1.5 rounded-full", on ? "bg-primary" : "bg-border")} />
                        <span className="min-w-0 flex-1"><span className="block font-mono text-[12px]">{m.id}</span><span className="block text-[11px] text-muted-foreground">{m.ctx} · {m.caps}{usedBy(m) && ` · used by ${usedBy(m)}`}</span></span>
                      </Button>
                    )
                  })}
                </div>
              </details>
            ))}
          </details>
        ))}
      </div>
      <div className="flex flex-col gap-2 border-t p-3">
        <div className="flex items-center gap-2">
          <span className="text-xs text-muted-foreground">Variant</span>
          {curM.vars.length ? <Seg label="Variant" value={cur.variant} onChange={(v) => set((s) => ({ override: { ...s.override, [agent]: { model: cur.model, variant: v } } }))} options={curM.vars.map((v) => ({ value: v, label: v }))} /> : <span className="text-xs">none offered</span>}
        </div>
        <div className="flex items-center gap-2 text-[11px] text-muted-foreground">
          <span className="min-w-0 flex-1">{isOv ? <>Session override for {agent} · <span className="text-foreground">config.json unchanged</span> ({cfg.model} · {cfg.variant})</> : <>Same as config.json → agents.{agent}</>}</span>
          {isOv && <Button size="xs" variant="outline" onClick={() => set((s) => ({ override: { ...s.override, [agent]: undefined } }))}><ArrowCounterClockwiseIcon /> Back to config</Button>}
        </div>
      </div>
    </div>
  )
}
