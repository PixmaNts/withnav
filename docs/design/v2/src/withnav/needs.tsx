import { useEffect } from "react"
import { BellIcon, BellSlashIcon, ArrowRightIcon, CheckCircleIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Switch } from "@/components/ui/switch"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import { useShell } from "@/shell/shell"
import { Label, Logo, Mono, Pill } from "./bits"
import { useNav } from "./store"

export function WaitingList({ compact }: { compact?: boolean }) {
  const { waiting, set } = useNav()
  const { setScreen } = useShell()
  if (!waiting.length) return <p className="flex items-center gap-2 p-3 text-muted-foreground"><CheckCircleIcon className="text-ok" /> Nothing is waiting for you.</p>
  return (
    <ul className="flex flex-col divide-y">
      {waiting.map(({ ws, s }) => (
        <li key={s.id}>
          <button type="button" onClick={() => { set({ ws: ws.id, session: s.id }); setScreen("session") }} className="flex w-full items-start gap-3 px-3 py-2.5 text-left hover:bg-muted">
            <span aria-hidden className="mt-1.5 size-2 shrink-0 rounded-full bg-warn" />
            <span className="min-w-0 flex-1">
              <span className="block font-medium [overflow-wrap:anywhere]">{s.title} <span className="font-normal text-muted-foreground">· {ws.name}</span></span>
              <span className="block truncate font-mono text-[12px] text-muted-foreground">{s.waiting}</span>
            </span>
            {!compact && <ArrowRightIcon className="mt-1 size-4 shrink-0 text-muted-foreground" />}
          </button>
        </li>
      ))}
    </ul>
  )
}

export function NeedsView() {
  const { waiting, workspaces, muted, set } = useNav()
  const { setTasks, data } = useShell()
  useEffect(() => setTasks([]), [setTasks])
  const first = waiting[0]
  return (
    <div className="min-h-0 flex-1 overflow-auto">
      <div className="mx-auto flex max-w-3xl flex-col gap-7 px-4 py-6 @3xl:px-6">
        <header>
          <h1 className="font-heading text-2xl font-semibold tracking-tight">Waiting for you</h1>
          <p className="text-muted-foreground">Every session blocked on your answer, across workspaces. One notification per blocked turn; answering anywhere closes it everywhere.</p>
        </header>
        {data === "empty" ? <Empty className="border"><EmptyHeader><EmptyMedia variant="icon"><BellIcon /></EmptyMedia><EmptyTitle>Quiet</EmptyTitle><EmptyDescription>Nothing is waiting. When Nav needs you and you are not looking, you get one notification per blocked turn.</EmptyDescription></EmptyHeader></Empty> : (
          <>
            <section className="overflow-hidden rounded-xl border bg-card"><WaitingList /></section>
            {first && (
              <section className="flex flex-col gap-2">
                <Label>The notification</Label>
                <div role="img" aria-label="Example of the browser notification" className="flex max-w-sm items-start gap-3 rounded-xl border bg-popover p-3 shadow-lg">
                  <Logo className="mt-0.5 size-6" />
                  <div className="min-w-0 text-[13px]">
                    <div className="font-medium">Nav is waiting for you in {first.s.title}</div>
                    <div className="truncate font-mono text-[12px] text-muted-foreground">{first.s.waiting}</div>
                    <div className="mt-1 text-[11px] text-muted-foreground">withnav · now</div>
                  </div>
                </div>
              </section>
            )}
            <section className="flex flex-col gap-2">
              <Label>Notify me per session</Label>
              <ul className="flex flex-col divide-y rounded-xl border bg-card">
                {workspaces.flatMap((ws) => ws.sessions.map((s) => (
                  <li key={s.id} className="flex items-center gap-3 px-3 py-2">
                    {s.muted ? <BellSlashIcon className="text-muted-foreground" aria-hidden /> : <BellIcon className="text-muted-foreground" aria-hidden />}
                    <span className="min-w-0 flex-1 truncate">{s.title} <span className="text-muted-foreground">· {ws.name}</span></span>
                    {s.state === "waiting" && <Pill tone="warn">waiting</Pill>}
                    <Switch aria-label={`Notify for ${s.title}`} checked={!s.muted} onCheckedChange={(on) => set({ muted: { ...muted, [s.id]: !on } })} />
                  </li>
                )))}
              </ul>
            </section>
            <p className="text-xs text-muted-foreground">Mute stops the notification and the sound, never the badge: a blocked session still shows a dot in the sidebar and here. <Mono>notify-desktop</Mono> mirrors it to your OS.</p>
            <Button variant="outline" className="self-start">Allow browser notifications</Button>
          </>
        )}
      </div>
    </div>
  )
}
