import { useId, useState, type ReactNode } from "react"
import { ArrowDownIcon, ArrowUpIcon, DotsSixVerticalIcon, FolderDashedIcon, FolderIcon, FolderPlusIcon, PencilSimpleIcon, SlidersHorizontalIcon, TrashIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { Input } from "@/components/ui/input"
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select"
import type { OwnPage } from "../engine/pages"
import { changeBar, type KeptBar } from "./client"
import { dragProps } from "./drag"
import { Chip, COLORS, ICONS, type Look } from "./looks"
import { createFolder, emptyFolder, folderOf, removeFolder, renameFolder, put, settle, step, type Folder } from "./model"
import type { Bar } from "./use"

/** A folder's id: `crypto.randomUUID` is missing where Bosco is reached without https, as at home. */
const folderId = () => `f-${Array.from(crypto.getRandomValues(new Uint8Array(8)), (b) => b.toString(16).padStart(2, "0")).join("")}`

/**
 * Where the owner arranges his applications: every gesture of the drag has its button here, so that the keyboard and a
 * phone do the same.
 */
export function Organise({ bar, compact, className }: { bar: Bar; compact?: boolean; className?: string }) {
  const [open, setOpen] = useState(false)
  return (
    <>
      <Button variant="ghost" size={compact ? "icon-sm" : "sm"} aria-label="Organiser" title="Organiser les applications" data-action="bar-organise" className={className} disabled={!bar.kept} onClick={() => setOpen(true)}>
        <SlidersHorizontalIcon aria-hidden />{!compact && "Organiser"}
      </Button>
      {open && (
        <Dialog open onOpenChange={(next) => { if (!next) setOpen(false) }}>
          <DialogContent className="flex max-h-[min(44rem,92dvh)] flex-col gap-3 sm:max-w-xl">
            <DialogHeader>
              <DialogTitle>Organiser vos applications</DialogTitle>
              <DialogDescription>Glissez une ligne, ou utilisez ses boutons. Supprimer un dossier ne supprime aucune application.</DialogDescription>
            </DialogHeader>
            <Lines bar={bar} />
          </DialogContent>
        </Dialog>
      )}
    </>
  )
}

function Lines({ bar }: { bar: Bar }) {
  const ids = bar.pages.map((p) => p.id)
  const there = new Set(ids)
  const folders = bar.entries.flatMap((e) => (e.folder ? [e.folder] : []))
  const change = (what: (a: KeptBar) => KeptBar) => void changeBar((a) => what(settle(a, ids)))
  const move = (key: string, by: -1 | 1) => change((a) => step(a, key, by, (p) => there.has(p)))
  const [name, setName] = useState("")
  const nameId = useId()
  const page = (p: OwnPage, nested: boolean) => (
    <Row key={p.id} id={p.id} name={p.label} nested={nested} look={bar.lookOf(p.id)} fallback={p.icon} chosen={bar.kept?.looks[p.id]} drag={dragProps(p.id, ids)} move={(by) => move(p.id, by)} change={change}>
      {folders.length > 0 && (
        <NativeSelect size="sm" aria-label={`Dossier de ${p.label}`} value={folderOf(bar.kept?.items ?? [], p.id)?.folder ?? ""} className="max-w-36 pointer-coarse:[&_select]:h-11"
          onChange={(e) => { const to = e.currentTarget.value || null; change((a) => put(a, p.id, to)) }}>
          <NativeSelectOption value="">Aucun dossier</NativeSelectOption>
          {folders.map((f) => <NativeSelectOption key={f.folder} value={f.folder}>{f.name}</NativeSelectOption>)}
        </NativeSelect>
      )}
    </Row>
  )
  return (
    <>
      {bar.notice && <p role="alert" className="m-0 rounded-md bg-warn/10 px-3 py-2">{bar.notice}</p>}
      <ul className="-mx-1 flex min-h-0 flex-1 list-none flex-col gap-1 overflow-y-auto px-1 py-0.5">
        {bar.entries.map((e) => (e.folder
          ? <FolderLines key={e.folder.folder} folder={e.folder} bar={bar} change={change} move={move} drag={dragProps(e.folder.folder, ids)}>{e.pages.map((p) => page(p, true))}</FolderLines>
          : page(e.page, false)))}
      </ul>
      <form className="flex flex-wrap items-end gap-2 border-t pt-3" onSubmit={(e) => {
        e.preventDefault()
        const called = name.trim()
        if (!called) return
        change((a) => createFolder(a, folderId(), called))
        setName("")
      }}>
        <label htmlFor={nameId} className="sr-only">Nom du nouveau dossier</label>
        <Input id={nameId} value={name} maxLength={40} placeholder="Nom du nouveau dossier" className="min-w-0 flex-[1_1_10rem] pointer-coarse:h-11" onChange={(e) => setName(e.currentTarget.value)} />
        <Button type="submit" variant="outline" disabled={!name.trim()}><FolderPlusIcon aria-hidden />Créer le dossier</Button>
      </form>
    </>
  )
}

type Change = (what: (a: KeptBar) => KeptBar) => void

function Act({ label, icon, disabled, onClick }: { label: string; icon: ReactNode; disabled?: boolean; onClick: () => void }) {
  return <Button variant="ghost" size="icon-sm" aria-label={label} title={label} disabled={disabled} className="pointer-coarse:size-11" onClick={onClick}>{icon}</Button>
}

/** One application or folder: its chip opens the icons and colours, then its name and what moves it. */
function Row({ id, name, nested, look, fallback, chosen, drag, move, change, label, children }: {
  id: string; name: string; nested?: boolean; look: Look; fallback?: OwnPage["icon"]; chosen?: Look; drag: ReturnType<typeof dragProps>
  move: (by: -1 | 1) => void; change: Change; label?: ReactNode; children?: ReactNode
}) {
  const [picking, setPicking] = useState(false)
  const choose = (part: Look | null) => change((a) => {
    const looks = { ...a.looks }
    if (part) looks[id] = { ...looks[id], ...part }
    else delete looks[id]
    return { ...a, looks }
  })
  return (
    <li data-row={id} {...drag} className={cn("flex list-none flex-col gap-2 rounded-lg border bg-card p-1.5", nested && "ml-6")}>
      <div className="flex flex-wrap items-center gap-1">
        <DotsSixVerticalIcon aria-hidden className="size-4 shrink-0 cursor-grab text-muted-foreground pointer-coarse:hidden" />
        <button type="button" aria-expanded={picking} aria-label={`Icône et couleur de ${name}`} title="Icône et couleur" onClick={() => setPicking(!picking)} className="grid size-9 shrink-0 place-items-center rounded-lg hover:bg-muted pointer-coarse:size-11">
          <Chip look={look} fallback={fallback} size="md" />
        </button>
        {label ?? <span className="min-w-0 flex-[1_1_7rem] truncate px-1">{name}</span>}
        <span className="ml-auto flex flex-wrap items-center gap-0.5">
          {children}
          <Act label={`Monter ${name}`} icon={<ArrowUpIcon aria-hidden />} onClick={() => move(-1)} />
          <Act label={`Descendre ${name}`} icon={<ArrowDownIcon aria-hidden />} onClick={() => move(1)} />
        </span>
      </div>
      {picking && (
        <div className="flex flex-col gap-2 border-t px-1 pt-2 pb-1">
          <div role="group" aria-label="Icône" className="grid grid-cols-[repeat(auto-fill,minmax(2.25rem,1fr))] gap-1 pointer-coarse:grid-cols-[repeat(auto-fill,minmax(2.75rem,1fr))]">
            {Object.entries(ICONS).map(([key, { icon: Drawn, label: said }]) => (
              <button key={key} type="button" aria-label={said} title={said} aria-pressed={look.icon === key} onClick={() => choose({ icon: key })}
                className={cn("grid h-9 place-items-center rounded-md border border-transparent hover:bg-muted pointer-coarse:h-11", look.icon === key && "border-primary bg-tint")}>
                <Drawn aria-hidden className="size-5" weight="duotone" />
              </button>
            ))}
          </div>
          <div className="flex flex-wrap items-center gap-1">
            <div role="group" aria-label="Couleur" className="flex flex-wrap gap-1">
              {Object.entries(COLORS).map(([key, { value, label: said }]) => (
                <button key={key} type="button" aria-label={said} title={said} aria-pressed={look.color === key} onClick={() => choose({ color: key })}
                  className={cn("grid size-9 place-items-center rounded-md border border-transparent hover:bg-muted pointer-coarse:size-11", look.color === key && "border-primary bg-tint")}>
                  <span aria-hidden className="size-4 rounded-full" style={{ background: value }} />
                </button>
              ))}
            </div>
            <Button variant="ghost" size="sm" className="ml-auto" disabled={!chosen} onClick={() => choose(null)}>D’origine</Button>
          </div>
        </div>
      )}
    </li>
  )
}

function FolderLines({ folder, bar, change, move, drag, children }: { folder: Folder; bar: Bar; change: Change; move: (key: string, by: -1 | 1) => void; drag: ReturnType<typeof dragProps>; children: ReactNode }) {
  const [renaming, setRenaming] = useState<string | null>(null)
  const id = folder.folder
  const label = renaming !== null && (
    <form className="flex min-w-0 flex-[1_1_12rem] items-center gap-1" onSubmit={(e) => {
      e.preventDefault()
      const called = renaming.trim()
      if (!called) return
      change((a) => renameFolder(a, id, called))
      setRenaming(null)
    }}>
      <Input aria-label="Nouveau nom du dossier" value={renaming} maxLength={40} autoFocus className="min-w-0 flex-1 pointer-coarse:h-11" onChange={(e) => setRenaming(e.currentTarget.value)} />
      <Button type="submit" size="sm" aria-label="Enregistrer le nom">OK</Button>
    </form>
  )
  return (
    <>
      <Row id={id} name={folder.name} look={bar.lookOf(id)} fallback={FolderIcon} chosen={bar.kept?.looks[id]} drag={drag} move={(by) => move(id, by)} change={change} label={label || undefined}>
        <Act label={`Renommer ${folder.name}`} icon={<PencilSimpleIcon aria-hidden />} onClick={() => setRenaming(folder.name)} />
        <Act label={`Vider ${folder.name}`} icon={<FolderDashedIcon aria-hidden />} disabled={!folder.pages.length} onClick={() => change((a) => emptyFolder(a, id))} />
        <Act label={`Supprimer ${folder.name}`} icon={<TrashIcon aria-hidden />} onClick={() => change((a) => { const looks = { ...a.looks }; delete looks[id]; return { ...removeFolder(a, id), looks } })} />
      </Row>
      {children}
    </>
  )
}
