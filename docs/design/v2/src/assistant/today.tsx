import { useEffect, useState } from "react"
import { AnimatePresence, motion, useReducedMotion } from "motion/react"
import { ArrowRightIcon, ArrowSquareOutIcon, PlugsIcon, SunHorizonIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Switch } from "@/components/ui/switch"
import { Label } from "@/components/ui/label"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import { cn, plural } from "@/lib/utils"
import { useShell } from "@/shell/shell"
import { Glyph } from "./glyph"
import { SectionTitle, WhoName } from "./bits"
import { AckCard, NeedCard } from "./need-card"
import type { Event, Item } from "./model"
import { useStore } from "./store"

const EASE = [0.23, 1, 0.32, 1] as const

export function Today() {
  const { s, v, run, openItem, setNav } = useStore()
  const { setTasks, data, setScreen } = useShell()
  const reduce = useReducedMotion()
  const open = v.needs.filter((n) => n.open)
  const shown = v.needs.filter((n) => n.open || s.ack[n.id])
  const list = Object.values(v.items)
  const team = list.filter((i) => i.group === "team" || i.group === "outside" || (i.group === "watching" && i.watch?.offer !== "active"))
  const bike = v.items.bike
  const offer = bike?.watch?.offer === "active" ? bike : null
  const done = list.filter((i) => i.group === "done").slice(0, 4)
  const failing = v.sources.filter((x) => !x.ok)

  // Acknowledgements live while you are on Today; leaving clears them.
  useEffect(() => () => { for (const id of ["pay", "rcpt", "repair", "swim", "offer", "ent"]) run({ type: "ackGone", id }) }, [run])

  useEffect(() => {
    const pay = v.needs.find((n) => n.id === "pay")
    const rep = v.needs.find((n) => n.id === "repair")
    setTasks([
      { label: "Hide the bike suggestion", note: "Ordinary action: the agent just does it.", steps: offer ? [{ ref: `Not now — ${offer.title}`, action: "press" }] : [] },
      { label: "Mark the November invoice paid", note: "Owner-only: you are asked first.", steps: pay ? [{ ref: `Mark paid — ${pay.title}`, action: "press" }] : [] },
      { label: "Approve the photo-sync repair", note: "Owner-only: deleting a file needs you.", steps: rep ? [{ ref: `Approve — ${rep.title}`, action: "press" }] : [] },
    ])
  }, [setTasks, v.needs, offer])

  if (data === "empty") return <EmptyToday />

  const youCount = open.length
  return (
    <div className="mx-auto grid w-full max-w-6xl gap-6 p-4 @3xl:p-6 @5xl:p-8 @3xl:grid-cols-[minmax(0,1fr)_19rem] @5xl:grid-cols-[minmax(0,1fr)_22rem]">
      <div className="flex min-w-0 flex-col gap-7">
        <header className="flex flex-col gap-1">
          <p className="text-xs text-muted-foreground">{s.day === 1 ? "Tuesday 1 December · 09:20" : "Friday 4 December · 08:05"}</p>
          <h1 className="font-heading text-2xl font-semibold tracking-tight">
            {youCount === 0 ? "Nothing needs you." : `${plural(youCount, "thing")} ${youCount === 1 ? "needs" : "need"} you.`}
          </h1>
          <p className="text-muted-foreground">The team is handling {plural(team.length, "other thing")}{failing.length ? `; ${plural(failing.length, "source")} couldn’t be checked` : ""}.</p>
        </header>

        <section aria-labelledby="needs" className="flex flex-col gap-3">
          <SectionTitle id="needs" count={open.length}>Needs you</SectionTitle>
          <div className="flex flex-col gap-3">
            <AnimatePresence initial={false} mode="popLayout">
              {shown.map((n) => (
                <motion.div
                  key={n.id}
                  layout={reduce ? false : "position"}
                  initial={{ opacity: 0, y: reduce ? 0 : 6 }}
                  animate={{ opacity: 1, y: 0 }}
                  exit={{ opacity: 0, transition: { duration: 0.12 } }}
                  transition={{ duration: 0.22, ease: EASE }}
                >
                  {n.open ? <NeedCard need={n} /> : <AckCard id={n.id} ack={s.ack[n.id]} title={n.title} />}
                </motion.div>
              ))}
            </AnimatePresence>
            {shown.length === 0 && <p className="rounded-xl border border-dashed p-4 text-muted-foreground">Nothing to decide. The team asks here, and in the right Telegram topic, when something is yours.</p>}
          </div>
        </section>

        {(failing.length > 0 || s.ack.ent) && (
          <section aria-labelledby="cc" className="flex flex-col gap-3">
            <SectionTitle id="cc">Couldn’t check</SectionTitle>
            {failing.map((src) => (
              <div key={src.id} className="flex flex-col gap-3 rounded-xl border border-warn/40 bg-warn/5 p-4 @lg:flex-row @lg:items-start">
                <PlugsIcon aria-hidden className="mt-0.5 size-5 shrink-0 text-warn" />
                <div className="min-w-0 flex-1">
                  <div className="font-medium [overflow-wrap:anywhere]">{src.name}: couldn’t check</div>
                  <p className="text-muted-foreground [overflow-wrap:anywhere]">{src.long}</p>
                  <p className="mt-1 text-xs text-muted-foreground">This is not “nothing new”. Until it reconnects, school messages are unknown.</p>
                </div>
                <Button variant="outline" aria-label={`Reconnect — ${src.name}`} onClick={() => run({ type: "reconnect" })} className="pressable shrink-0">Reconnect</Button>
              </div>
            ))}
            {s.ack.ent && failing.length === 0 && <AckCard id="ent" ack={{ text: "School portal reconnected", sub: `Checked at ${s.entAt}: nothing new since Mon 18:04.` }} title="School portal" />}
          </section>
        )}

        {offer && offer.watch && (
          <section aria-labelledby="look" className="flex flex-col gap-3">
            <SectionTitle id="look" aside="Suggestions expire on their own">Worth a look</SectionTitle>
            <div className="flex flex-col gap-3 rounded-xl border bg-card p-4 @lg:flex-row @lg:items-center">
              <Glyph icon="tag" className="size-5 text-car" />
              <div className="min-w-0 flex-1">
                <button type="button" onClick={() => openItem("bike")} className="text-left font-medium hover:underline underline-offset-4 [overflow-wrap:anywhere]">{offer.title}</button>
                <p className="text-muted-foreground [overflow-wrap:anywhere]">€229 at {v.items.bike.facts[2][1].split(",")[0]}, €31 under your target. <span className="text-foreground">Until Thu 3 Dec.</span></p>
              </div>
              <div className="flex shrink-0 gap-2">
                <Button size="sm" aria-label={`Open offer — ${offer.title}`} onClick={() => run({ type: "openOffer" })} className="pressable"><ArrowSquareOutIcon /> Open offer</Button>
                <Button size="sm" variant="outline" aria-label={`Not now — ${offer.title}`} onClick={() => run({ type: "hideOffer", via: "web" })} className="pressable">Not now</Button>
              </div>
            </div>
          </section>
        )}
        {s.ack.offer && !offer && bike && (
          <section aria-label="Worth a look" className="flex flex-col gap-3">
            <SectionTitle>Worth a look</SectionTitle>
            <AckCard id="offer" ack={{ text: "Hidden. Shopper keeps watching.", sub: "It will suggest again only if a new offer is under €260.", undo: true }} title={bike.title} />
          </section>
        )}

        <section aria-labelledby="team" className="flex flex-col gap-3">
          <SectionTitle id="team" count={team.length}>The team is handling</SectionTitle>
          <ul className="flex flex-col divide-y rounded-xl border bg-card">
            {team.map((i) => <TeamRow key={i.id} item={i} onOpen={() => openItem(i.id)} />)}
          </ul>
        </section>
      </div>

      <aside className="flex min-w-0 flex-col gap-7">
        <Sources />
        <Timeline events={v.timeline} onOpen={openItem} />
        <section aria-labelledby="done" className="flex flex-col gap-3">
          <SectionTitle id="done" aside={<button type="button" className="hover:text-foreground" onClick={() => { setNav({ workTab: "done" }); setScreen("work") }}>All done</button>}>Done recently</SectionTitle>
          <ul className="flex flex-col gap-1">
            {done.map((i) => (
              <li key={i.id}>
                <button type="button" onClick={() => openItem(i.id)} className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left hover:bg-muted">
                  <Glyph icon="check" className="text-ok" /><span className="min-w-0 flex-1 truncate">{i.title}</span><span className="shrink-0 text-xs text-muted-foreground">{i.due}</span>
                </button>
              </li>
            ))}
          </ul>
        </section>
      </aside>
    </div>
  )
}

function TeamRow({ item, onOpen }: { item: Item; onOpen: () => void }) {
  return (
    <li>
      <button type="button" onClick={onOpen} className="group flex w-full items-start gap-3 px-4 py-3 text-left hover:bg-muted/60">
        <Glyph icon={item.icon} className="mt-0.5 text-muted-foreground" />
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
            <span className="min-w-0 font-medium [overflow-wrap:anywhere]">{item.title}</span>
          </div>
          <div className="text-xs text-muted-foreground [overflow-wrap:anywhere]">{item.short}</div>
        </div>
        <div className="flex shrink-0 flex-col items-end gap-1 text-xs">
          <WhoName who={item.next} plain className="text-muted-foreground" />
        </div>
        <ArrowRightIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-muted-foreground opacity-0 transition-opacity group-hover:opacity-100 [@media(hover:none)]:hidden" />
      </button>
    </li>
  )
}

function Sources() {
  const { v } = useStore()
  return (
    <section aria-labelledby="sources" className="flex flex-col gap-3">
      <SectionTitle id="sources" aside="last successful check">Sources</SectionTitle>
      <ul className="flex flex-col gap-1.5 text-[13px]">
        {v.sources.map((src) => (
          <li key={src.id} className="flex items-start gap-2">
            <span aria-hidden className={cn("mt-1.5 size-2 shrink-0 rounded-full", src.ok ? "bg-ok" : "bg-warn")} />
            <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">{src.name}</span>
            <span className={cn("shrink-0 text-right text-xs", src.ok ? "text-muted-foreground" : "text-warn")}>{src.short}</span>
          </li>
        ))}
      </ul>
    </section>
  )
}

export function Timeline({ events, onOpen, title = "Timeline" }: { events: Event[]; onOpen: (id: string) => void; title?: string }) {
  const [routine, setRoutine] = useState(false)
  const shown = events.filter((e) => routine || !e.routine).slice().reverse()
  const hidden = events.length - events.filter((e) => !e.routine).length
  const days = [4, 1].map((d) => ({ d, ev: shown.filter((e) => e.day === d) })).filter((x) => x.ev.length)
  return (
    <section aria-labelledby="tl" className="flex flex-col gap-3">
      <SectionTitle id="tl" aside={
        <span className="flex items-center gap-2">
          <Switch id="routine" checked={routine} onCheckedChange={setRoutine} aria-label="Show routine activity" />
          <Label htmlFor="routine" className="text-xs font-normal text-muted-foreground">Routine{!routine && hidden ? ` (${hidden})` : ""}</Label>
        </span>
      }>{title}</SectionTitle>
      {days.map(({ d, ev }) => (
        <div key={d} className="flex flex-col gap-1">
          <div className="px-0.5 text-xs font-medium text-muted-foreground">{d === 1 ? "Tue 1 Dec" : "Since Wed"}</div>
          <ol className="flex flex-col">
            {ev.map((e, i) => (
              <li key={i} className="grid grid-cols-[3.25rem_1rem_minmax(0,1fr)] items-start gap-2 py-1 text-[13px]">
                <span className="num text-right text-xs text-muted-foreground">{e.t.replace(/^(Wed|Thu|Fri) /, "")}</span>
                <span className="pt-0.5"><Glyph icon={e.icon} className={cn("size-3.5", e.who === "you" ? "text-foreground" : "text-muted-foreground")} /></span>
                <span className={cn("min-w-0 [overflow-wrap:anywhere]", e.routine && "text-muted-foreground")}>
                  {e.item ? <button type="button" className="text-left hover:underline underline-offset-4 decoration-border" onClick={() => onOpen(e.item!)}>{e.text}</button> : e.text}
                </span>
              </li>
            ))}
          </ol>
        </div>
      ))}
    </section>
  )
}

function EmptyToday() {
  return (
    <div className="flex flex-1 items-center justify-center p-6">
      <Empty className="max-w-md">
        <EmptyHeader>
          <EmptyMedia variant="icon"><SunHorizonIcon /></EmptyMedia>
          <EmptyTitle>Nothing to show yet</EmptyTitle>
          <EmptyDescription>Connect the family mailbox, or forward a bill to the Coordinator in Telegram › General. Today fills in as work arrives; routine checks stay in the timeline.</EmptyDescription>
        </EmptyHeader>
        <div className="flex gap-2"><Button>Connect a mailbox</Button><Button variant="outline">Open Telegram setup</Button></div>
      </Empty>
    </div>
  )
}
