import { useEffect } from "react"
import { ArrowLeftIcon, CheckIcon, StopIcon, SteeringWheelIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Breadcrumb, BreadcrumbItem, BreadcrumbLink, BreadcrumbList, BreadcrumbPage, BreadcrumbSeparator } from "@/components/ui/breadcrumb"
import { Trace, TraceDescription, TraceIcon, TraceLine, TraceTitle } from "@/components/ui/trace"
import { Spinner } from "@/components/ui/spinner"
import { Seg } from "@/components/seg"
import { useShell } from "@/shell/shell"
import { CrewName, Label, Mono, Pill } from "./bits"
import { useState } from "react"

export function SubagentView() {
  const { setScreen, setTasks } = useShell()
  const [delivery, setDelivery] = useState<"next-turn" | "steer" | "interrupt">("next-turn")
  useEffect(() => setTasks([{ label: "Stop the subagent", note: "Ordinary: stops Vigie; the parent keeps going.", steps: [{ ref: "Stop @vigie", action: "press" }] }]), [setTasks])
  return (
    <div className="min-h-0 flex-1 overflow-auto">
      <div className="mx-auto flex max-w-3xl flex-col gap-5 px-4 py-6 @3xl:px-6">
        <div className="flex items-center gap-2">
          <Button size="icon-sm" variant="ghost" aria-label="Back to the parent session" onClick={() => setScreen("session")}><ArrowLeftIcon /></Button>
          <Breadcrumb><BreadcrumbList>
            <BreadcrumbItem><BreadcrumbLink render={<button type="button" onClick={() => setScreen("session")} />}>refactor-parser</BreadcrumbLink></BreadcrumbItem>
            <BreadcrumbSeparator /><BreadcrumbItem><BreadcrumbPage>@vigie</BreadcrumbPage></BreadcrumbItem>
          </BreadcrumbList></Breadcrumb>
          <Pill tone="sub" className="ml-auto"><Spinner className="size-3" /> running · 0:42</Pill>
        </div>
        <section className="flex flex-col gap-2 rounded-lg border bg-card p-4">
          <Label>Task</Label>
          <p>Map parser call sites: every caller of <Mono>toml::from_str</Mono> and <Mono>Config::load</Mono>, with file:line.</p>
          <dl className="grid grid-cols-[6.5rem_1fr] gap-y-1.5 text-[13px]">
            <dt className="text-muted-foreground">Spawned by</dt><dd><CrewName id="build" /> in refactor-parser</dd>
            <dt className="text-muted-foreground">Agent</dt><dd><CrewName id="vigie" /> · The Lookout</dd>
            <dt className="text-muted-foreground">Tools</dt><dd>glob · grep · read <span className="text-muted-foreground">(read-only)</span></dd>
            <dt className="text-muted-foreground">Model</dt><dd className="font-mono text-[12px]">omniroute/openai/gpt-6-luna · medium</dd>
            <dt className="text-muted-foreground">Delivery</dt><dd><Seg label="Delivery" value={delivery} onChange={setDelivery} options={[{ value: "next-turn", label: "next turn" }, { value: "steer", label: "steer" }, { value: "interrupt", label: "interrupt" }]} /></dd>
          </dl>
        </section>
        <section className="flex flex-col gap-2">
          <Label>Tool calls</Label>
          <Trace className="gap-1">
            {[["glob src/**/*.rs", "38 files", false], ['grep "toml::from_str"', "7 matches", false], ["read src/loader.rs", "140 lines", false], ["read src/server/config.rs", "running", true]].map(([t, m, run]) => (
              <TraceLine key={t as string} status={run ? "running" : undefined} className="gap-2">
                <TraceIcon>{run ? <Spinner className="size-3.5" /> : <CheckIcon className="size-3.5 text-ok" />}</TraceIcon>
                <TraceTitle className="font-mono text-[12px]">{t as string}</TraceTitle><TraceDescription className="text-xs">{m as string}</TraceDescription>
              </TraceLine>
            ))}
          </Trace>
        </section>
        <section className="flex flex-col gap-2">
          <Label>Findings so far</Label>
          <ul className="flex flex-col gap-1 text-[13px]">
            {[["src/config.rs:42", "Config::load, public"], ["src/loader.rs:88", "calls Config::load(p)"], ["src/server/config.rs:31", "calls toml::from_str directly"]].map(([l, t]) => <li key={l}><button type="button" className="font-mono text-[12px] text-info hover:underline">{l}</button> <span className="text-muted-foreground">—</span> {t}</li>)}
          </ul>
        </section>
        <p className="text-xs text-muted-foreground">On finish, <Mono>subagent.done</Mono> joins the parent’s next turn. The parent never blocks.</p>
        <div className="flex gap-2">
          <Button variant="outline" aria-label="Steer @vigie"><SteeringWheelIcon /> Steer</Button>
          <Button variant="outline" aria-label="Stop @vigie" className="text-destructive"><StopIcon /> Stop</Button>
        </div>
      </div>
    </div>
  )
}
