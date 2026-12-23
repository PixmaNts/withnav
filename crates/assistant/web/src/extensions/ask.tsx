import { useState, type FormEvent } from "react"
import { UploadSimpleIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { Input } from "@/components/ui/input"
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select"
import { Textarea } from "@/components/ui/textarea"
import { ADD_TASK } from "../display/display"
import type { Field, Press, With } from "../display/read"
import { visible, words } from "../display/values"
import { EngineError, reasonOf } from "../engine/api"
import { sendFile } from "./client"
import { Reason } from "./words"

export type Question = { tool: string; label: string; about?: string; /** The line its button stands on: « Reclasser » alone did not say what (2026-12-23). */ on?: string; fields: Field[]; given: With; file?: File; /** Of the page it was asked on. */ version?: number }

/** Why it did not work, always a sentence: « malformed » alone was all the owner read (2026-12-23). */
export function why(e: unknown): string {
  if (!(e instanceof EngineError)) return e instanceof Error && e.name === "Error" ? e.message : `Bosco n’a pas répondu (${reasonOf(e)}).`
  if (e.code === "disk_full") return `Rien n’a été enregistré : ${reasonOf(e)}.`
  const said = e.fields.map((f) => f.message).filter(Boolean).join(" ; ")
  if (e.status !== null && e.status >= 400 && e.status < 500) return `Bosco a refusé cette demande (${said || reasonOf(e)}). Rien n’a été fait.`
  return `Bosco n’a pas donné de réponse lisible (${reasonOf(e)}). Regardez ce qu’il en est avant de recommencer.`
}

/** What the owner typed for `field`, as its tool takes it; the error is said beside the form. */
function valueOf(field: Field, typed: string): unknown {
  if (!typed) {
    if (!field.optional) throw new Error(`« ${field.label} » est vide.`)
    return null
  }
  if (!["money", "number", "integer"].includes(field.kind)) return typed
  const number = Number(typed.replace(/[\s\u202f\u00a0€]/g, "").replace(",", "."))
  if (!Number.isFinite(number)) throw new Error(`« ${field.label} » n’est pas un nombre.`)
  if (field.kind === "integer" && !Number.isInteger(number)) throw new Error(`« ${field.label} » n’est pas un nombre entier.`)
  return field.kind === "money" ? Math.round(number * 100) : number
}

/** Bosco's own dialog for the inputs a button left out: the extension draws no form and sees what he sends only. */
export function Ask({ question, close, send }: { question: Question; close: () => void; send: (given: With) => Promise<void> }) {
  const [files, setFiles] = useState<Record<string, File>>(() => {
    const first = question.fields.find((f) => f.kind === "file")
    return first && question.file ? { [first.name]: question.file } : {}
  })
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    const form = new FormData(event.currentTarget)
    setBusy(true); setError(null)
    try {
      const given: With = { ...question.given }
      for (const field of question.fields) {
        const file = files[field.name]
        if (field.kind === "boolean") given[field.name] = form.get(field.name) === "on"
        else if (field.kind !== "file") given[field.name] = valueOf(field, String(form.get(field.name) ?? "").trim())
        else if (file) given[field.name] = await sendFile(file)
        else if (field.optional) given[field.name] = null
        else throw new Error("Choisissez d’abord un fichier.")
      }
      await send(given)
    } catch (e) { setError(why(e)); setBusy(false) }
  }
  return (
    <Dialog open onOpenChange={(open) => { if (!open) close() }}>
      <DialogContent className="max-h-[calc(100dvh-1.5rem)] w-[calc(100vw-1.5rem)] max-w-lg overflow-auto" showCloseButton={false} data-section="extension-ask">
        <form className="contents" onSubmit={(event) => void submit(event)}>
          <DialogHeader><DialogTitle>{question.label}</DialogTitle>{question.on ? <DialogDescription className="font-medium text-foreground [overflow-wrap:anywhere]">Pour {question.on}</DialogDescription> : question.about && <DialogDescription>{question.about}</DialogDescription>}</DialogHeader>
          <div className="flex flex-col gap-4">{question.fields.map((f) => <Entry key={f.name} field={f} file={files[f.name]} setFile={(file) => setFiles((all) => ({ ...all, [f.name]: file }))} />)}</div>
          {error && <div role="alert" className="text-destructive"><Reason text={error} /></div>}
          <DialogFooter><Button type="button" variant="outline" onClick={close}>Annuler</Button><Button type="submit" disabled={busy}>{busy ? "Un instant…" : question.label}</Button></DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}

/** Why a task was not added. The engine's own words on a refused field are for programs. */
function notAdded(e: unknown): string {
  if (!(e instanceof EngineError) || e.unknown || e.status === null) return "Bosco n’a pas répondu : regardez dans Travail si la tâche y est avant de recommencer."
  const past = e.fields.some((f) => f.path.endsWith("due_at") && f.message.startsWith("in the past"))
  return `La tâche n’a pas été ajoutée : ${past ? "son échéance est déjà passée" : e.code === "disk_full" ? reasonOf(e) : `Bosco a refusé la demande (${reasonOf(e)})`}.`
}

/** What « Ajouter à mes tâches » is about to write, shown before it is: the extension chose the words, he decides. */
export function AddTask({ task, close, add }: { task: NonNullable<Press["task"]>; close: () => void; add: () => Promise<void> }) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const confirm = async () => {
    setBusy(true); setError(null)
    try { await add() } catch (e) { setError(notAdded(e)); setBusy(false) }
  }
  return (
    <Dialog open onOpenChange={(open) => { if (!open) close() }}>
      <DialogContent className="w-[calc(100vw-1.5rem)] max-w-lg" showCloseButton={false} data-section="extension-task">
        <DialogHeader><DialogTitle>{ADD_TASK}</DialogTitle><DialogDescription>Cette tâche sera créée dans Travail.</DialogDescription></DialogHeader>
        <dl className="m-0 flex flex-col gap-2">
          <div><dt className="text-meta text-muted-foreground">Titre</dt><dd className="m-0 font-medium [overflow-wrap:anywhere]">{visible(task.title)}</dd></div>
          <div><dt className="text-meta text-muted-foreground">Échéance</dt><dd className="m-0 font-medium">{task.due ? words(task.due) : "Aucune"}</dd></div>
        </dl>
        {error && <div role="alert" className="text-destructive"><Reason text={error} /></div>}
        <DialogFooter><Button type="button" variant="outline" onClick={close}>Annuler</Button><Button type="button" disabled={busy} onClick={() => void confirm()}>{busy ? "Un instant…" : "Ajouter"}</Button></DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

/** Few choices are buttons, more are a list. */
const FEW = 6

function Entry({ field, file, setFile }: { field: Field; file?: File; setFile: (file: File) => void }) {
  const [choice, setChoice] = useState(""), [over, setOver] = useState(false)
  const label = <span className="font-medium">{field.label}{field.optional && <span className="font-normal text-muted-foreground"> (facultatif)</span>}</span>
  const column = "flex flex-col gap-1.5"
  switch (field.kind) {
    case "choice":
      if (field.choices.length > FEW) return <label className={column}>{label}<NativeSelect name={field.name} defaultValue="" className="w-full"><NativeSelectOption value="">Choisir…</NativeSelectOption>{field.choices.map((c) => <NativeSelectOption key={c} value={c}>{c}</NativeSelectOption>)}</NativeSelect></label>
      return (
        <div role="group" aria-label={field.label} className={column}>{label}<input type="hidden" name={field.name} value={choice} />
          <span className="flex flex-wrap gap-1.5">{field.choices.map((c) => <Button key={c} type="button" size="sm" variant={choice === c ? "default" : "outline"} aria-pressed={choice === c} onClick={() => setChoice(choice === c ? "" : c)}>{c}</Button>)}</span>
        </div>
      )
    case "boolean": return <label className="flex items-center gap-2"><input type="checkbox" name={field.name} className="size-4 accent-primary" />{label}</label>
    case "file": return (
      <label className={column}>{label}
        <span className={cn("flex min-h-24 cursor-pointer flex-col items-center justify-center gap-1 rounded-lg border border-dashed p-3 text-center text-muted-foreground hover:bg-muted", over && "border-primary bg-tint")}
          onDragOver={(e) => { e.preventDefault(); setOver(true) }} onDragLeave={() => setOver(false)} onDrop={(e) => { e.preventDefault(); setOver(false); const dropped = e.dataTransfer.files[0]; if (dropped) setFile(dropped) }}>
          <UploadSimpleIcon aria-hidden className="size-5" />
          {file ? <span className="font-medium text-foreground [overflow-wrap:anywhere]">{file.name}</span> : <span>Déposez un fichier ici, ou touchez pour le choisir</span>}
          <span className="text-meta">CSV ou texte, 3 Mio au plus ; un autre fichier, un PDF par exemple, si un outil le lit, 10 Mo au plus</span>
        </span>
        <input type="file" className="sr-only" onChange={(e) => { const chosen = e.currentTarget.files?.[0]; if (chosen) setFile(chosen) }} />
      </label>
    )
    case "text": return <label className={column}>{label}<Textarea name={field.name} rows={4} /></label>
    default: return (
      <label className={column}>{label}<Input name={field.name} type={field.kind === "date" ? "date" : "text"} autoComplete="off" placeholder={field.kind === "money" ? "en euros" : undefined}
        inputMode={field.kind === "integer" ? "numeric" : field.kind === "number" || field.kind === "money" ? "decimal" : undefined} /></label>
    )
  }
}
