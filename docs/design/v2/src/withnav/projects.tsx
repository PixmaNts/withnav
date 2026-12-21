import { useEffect, useState } from "react"
import { GitBranchIcon, FolderSimpleIcon, PlusIcon, XIcon, CaretRightIcon, QuestionIcon, UsersThreeIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group"
import { Label as FieldLabel } from "@/components/ui/label"
import { Input } from "@/components/ui/input"
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import { toast } from "@/components/ui/toast"
import { cn } from "@/lib/utils"
import { useShell } from "@/shell/shell"
import { CrewName, Label, Mono, Pill } from "./bits"
import { GROUPS, PROJECTS } from "./data"

export function ProjectsView() {
  const { setTasks, data } = useShell()
  const [group, setGroup] = useState<string | null>(null)
  const [proj, setProj] = useState("withnav")
  const [groupsOf, setGroupsOf] = useState<Record<string, string[]>>(Object.fromEntries(PROJECTS.map((p) => [p.id, p.groups])))
  const [ask, setAsk] = useState(false)
  useEffect(() => setTasks([{ label: "Answer the new-project question", note: "Ordinary: grouping is reversible and kept in history.", steps: [] }]), [setTasks])
  if (data === "empty") return <div className="flex flex-1 items-center justify-center p-6"><Empty><EmptyHeader><EmptyMedia variant="icon"><UsersThreeIcon /></EmptyMedia><EmptyTitle>No groups yet</EmptyTitle><EmptyDescription>A project appears the first time a session starts in a git repository. Groups let projects share memory items.</EmptyDescription></EmptyHeader><Button><PlusIcon /> Create a group</Button></Empty></div>
  const shown = PROJECTS.filter((p) => !group || (group === "none" ? !groupsOf[p.id].length : groupsOf[p.id].includes(group)))
  const p = PROJECTS.find((x) => x.id === proj)!
  const move = (id: string, g: string, add: boolean) => {
    setGroupsOf((s) => ({ ...s, [id]: add ? [...s[id], g] : s[id].filter((x) => x !== g) }))
    toast(add ? `Added to ${g}` : `Removed from ${g}`, { description: "Kept in the project’s history.", action: { label: "Undo", onAction: () => setGroupsOf((s) => ({ ...s, [id]: add ? s[id].filter((x) => x !== g) : [...s[id], g] })) } })
  }
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <header className="flex flex-wrap items-center gap-3 border-b px-4 py-2.5">
        <h1 className="font-heading text-lg font-semibold tracking-tight">Projects</h1>
        <span className="text-xs text-muted-foreground">A project is a git repository. Groups share memory items with their projects.</span>
        <div className="ml-auto flex gap-2"><Button size="sm" variant="outline" onClick={() => setAsk(true)}><QuestionIcon /> New-project question</Button><Button size="sm"><PlusIcon /> Create group</Button></div>
      </header>
      <div className="grid min-h-0 flex-1 overflow-auto @3xl:grid-cols-[13rem_16rem_minmax(0,1fr)] @3xl:overflow-hidden">
        <nav aria-label="Groups" className="flex flex-col gap-0.5 border-b p-2 @3xl:overflow-auto @3xl:border-r @3xl:border-b-0">
          <button type="button" onClick={() => setGroup(null)} className={cn("rounded-md px-2.5 py-1.5 text-left hover:bg-muted", !group && "bg-tint")}>All projects</button>
          {GROUPS.map((g) => (
            <button key={g.id} type="button" onClick={() => setGroup(g.id)} className={cn("flex flex-col rounded-md px-2.5 py-1.5 text-left hover:bg-muted", group === g.id && "bg-tint")}>
              <span className={cn(g.id !== "none" && "font-mono text-[13px]")}>{g.name}</span><span className="text-[11px] text-muted-foreground">{g.members} projects · {g.items} items</span>
            </button>
          ))}
        </nav>
        <ul className="flex flex-col gap-0.5 border-b p-2 @3xl:overflow-auto @3xl:border-r @3xl:border-b-0">
          {shown.map((x) => (
            <li key={x.id}><button type="button" onClick={() => setProj(x.id)} className={cn("flex w-full flex-col rounded-md px-2.5 py-2 text-left hover:bg-muted", proj === x.id && "bg-tint")}>
              <span className="font-medium">{x.name}</span><Mono className="truncate text-[11px] text-muted-foreground">{x.repo}</Mono>
            </button></li>
          ))}
        </ul>
        <article className="flex min-h-0 flex-col gap-5 p-4 @3xl:overflow-auto @3xl:p-6">
          <header><h2 className="font-heading text-xl font-semibold tracking-tight">{p.name}</h2><Mono className="text-muted-foreground">{p.remote}</Mono></header>
          <section className="flex flex-col gap-2"><Label>Groups</Label>
            <div className="flex flex-wrap items-center gap-1.5">
              {groupsOf[p.id].map((g) => <span key={g} className="inline-flex items-center gap-1 rounded-full border bg-card py-0.5 pr-1 pl-2.5 font-mono text-[12px]">{g}<button type="button" aria-label={`Remove ${p.name} from ${g}`} className="rounded-full p-0.5 hover:bg-muted" onClick={() => move(p.id, g, false)}><XIcon className="size-3" /></button></span>)}
              {GROUPS.filter((g) => g.id !== "none" && !groupsOf[p.id].includes(g.id)).map((g) => <Button key={g.id} size="xs" variant="ghost" onClick={() => move(p.id, g.id, true)}><PlusIcon /> {g.name}</Button>)}
            </div>
          </section>
          <section className="flex flex-col gap-2"><Label>Worktrees</Label>
            <ul className="flex flex-col divide-y rounded-lg border bg-card">{p.worktrees.map((w) => <li key={w.path} className="flex items-center gap-2 px-3 py-2"><FolderSimpleIcon className="text-muted-foreground" /><Mono className="min-w-0 flex-1 truncate">{w.path}</Mono><span className="flex items-center gap-1 text-xs text-muted-foreground"><GitBranchIcon />{w.branch}</span></li>)}</ul>
          </section>
          <section className="flex flex-col gap-2"><Label>Sessions · recent first</Label>
            <ul className="flex flex-col divide-y rounded-lg border bg-card">{p.sessions.map((s) => <li key={s.title} className="flex items-center gap-2 px-3 py-2"><span className="min-w-0 flex-1 truncate">{s.title}</span><CrewName id={s.agent} plain className="text-xs text-muted-foreground" /><Pill tone={s.status.startsWith("waiting") ? "warn" : "muted"}>{s.status}</Pill><span className="w-16 text-right text-xs text-muted-foreground">{s.when}</span></li>)}</ul>
            <div className="flex gap-2"><Button size="xs" variant="ghost">Attach a session</Button><Button size="xs" variant="ghost">Rename</Button></div>
          </section>
          {p.history.length > 0 && (
            <details className="group">
              <summary className="flex w-fit cursor-pointer list-none items-center gap-1 text-xs text-muted-foreground hover:text-foreground"><CaretRightIcon className="size-3 transition-transform group-open:rotate-90" /> History</summary>
              <ul className="mt-2 flex flex-col gap-1 border-l pl-3 text-[13px] text-muted-foreground">{p.history.map((h) => <li key={h}>{h}</li>)}</ul>
            </details>
          )}
        </article>
      </div>
      <NewProjectQuestion open={ask} onClose={() => setAsk(false)} />
    </div>
  )
}

function NewProjectQuestion({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [v, setV] = useState("infra")
  return (
    <Dialog open={open} onOpenChange={(o) => !o && onClose()}>
      <DialogContent>
        <DialogHeader><DialogTitle>Which group does <span className="font-mono">nas-backup</span> belong to?</DialogTitle><DialogDescription>First session in <span className="font-mono">~/dev/nas-backup</span>. You can change it later.</DialogDescription></DialogHeader>
        <RadioGroup value={v} onValueChange={(x) => setV(String(x))} aria-label="Group for nas-backup" className="flex flex-col gap-2">
          {[...GROUPS.filter((g) => g.id !== "none").map((g) => [g.id, g.name, `${g.members} projects`]), ["new", "A new group…", ""], ["none", "No group", "only global items apply"]].map(([id, name, sub]) => (
            <div key={id} className="flex items-center gap-2.5 rounded-md border px-3 py-2"><RadioGroupItem value={id} id={`g-${id}`} /><FieldLabel htmlFor={`g-${id}`} className="flex-1 font-normal"><span className={cn(id !== "new" && id !== "none" && "font-mono")}>{name}</span>{sub && <span className="ml-2 text-xs text-muted-foreground">{sub}</span>}</FieldLabel></div>
          ))}
        </RadioGroup>
        {v === "new" && <Input aria-label="New group name" placeholder="Group name" autoFocus />}
        <p className="text-xs text-muted-foreground">Items scoped to the group are shared with its projects; global items are shared everywhere.</p>
        <DialogFooter><Button variant="ghost" onClick={onClose}>Ask me later</Button><Button onClick={() => { toast(`nas-backup joined ${v === "none" ? "no group" : v}`); onClose() }}>Save</Button></DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
