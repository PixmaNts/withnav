import { useId, useRef, useState, type FormEvent } from "react"
import { PlayIcon, BracketsCurlyIcon, FlaskIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { Textarea } from "@/components/ui/textarea"
import type { Json } from "../api"
import { useStore } from "../store"
import { StatusLine } from "../ui"

const KINDS = [
  { value: "mail", label: "mail" },
  { value: "invoice", label: "invoice (facture)" },
  { value: "receipt", label: "receipt (reçu)" },
  { value: "other", label: "Autre type" },
] as const
type Choice = (typeof KINDS)[number]["value"]

const isObject = (v: unknown): v is { [key: string]: Json } => v !== null && typeof v === "object" && !Array.isArray(v)

/** The property names and types the active workflow of this kind declares in its schema: real server data only. */
function declared(schema: Json): string[] {
  if (!isObject(schema) || !isObject(schema.properties)) return []
  return Object.entries(schema.properties).map(([name, p]) => {
    const t = isObject(p) ? p.type : undefined
    const type = typeof t === "string" ? t : Array.isArray(t) ? t.filter((x) => typeof x === "string").join(" ou ") : ""
    return type ? `${name} (${type})` : name
  })
}

/**
 * A hand-written event sent to POST /api/run. It goes through the approved workflow of that kind, whose simulated
 * tools really change the server's in-memory tasks and notifications; nothing leaves the machine.
 */
export function ManualEvent() {
  const { app, event, runEvent } = useStore()
  const id = useId()
  const [choice, setChoice] = useState<Choice>("mail")
  const [other, setOther] = useState("")
  const [payload, setPayload] = useState("{}")
  const [errors, setErrors] = useState<{ kind?: string; payload?: string }>({})
  const otherRef = useRef<HTMLInputElement>(null)
  const payloadRef = useRef<HTMLTextAreaElement>(null)
  if (!app) return null

  const kind = choice === "other" ? other.trim() : choice
  const workflow = kind ? app.workflows.find((w) => w.kind === kind) : undefined
  const fields = workflow ? declared(workflow.schema) : []

  const parse = (): { [key: string]: Json } | string => {
    let v: unknown
    try { v = JSON.parse(payload) } catch (e) { return `JSON invalide : ${e instanceof Error ? e.message : "lecture impossible"}.` }
    return isObject(v) ? v : "Le contenu doit être un objet JSON : { … }."
  }

  const submit = async (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault()
    const next: typeof errors = {}
    if (!kind) next.kind = "Écrivez le type de l’événement."
    const parsed = parse()
    if (typeof parsed === "string") next.payload = parsed
    setErrors(next)
    if (next.kind) { otherRef.current?.focus(); return }
    if (next.payload || typeof parsed === "string") { payloadRef.current?.focus(); return }
    await runEvent(kind, parsed)
  }

  const format = () => {
    const parsed = parse()
    if (typeof parsed === "string") { setErrors((x) => ({ ...x, payload: parsed })); payloadRef.current?.focus(); return }
    setPayload(JSON.stringify(parsed, null, 2))
    setErrors((x) => ({ ...x, payload: undefined }))
  }

  return (
    <section aria-labelledby={`${id}-title`} className="flex flex-col gap-3 rounded-xl border border-dashed bg-card p-4">
      <div className="flex flex-wrap items-center gap-2">
        <FlaskIcon aria-hidden className="size-5 text-warn" />
        <h2 id={`${id}-title`} className="m-0 font-heading text-lead font-semibold tracking-tight">Tester un événement simulé</h2>
      </div>
      <p className="m-0 text-muted-foreground">
        Un événement écrit à la main passe par le workflow actif de son type, comme un mail lu. Ses outils sont factices : rien ne sort de la machine,
        mais les tâches et notifications qu’ils créent s’ajoutent réellement à l’état en mémoire du serveur. La trace remplace celle de la dernière exécution.
      </p>
      <form noValidate onSubmit={(e) => void submit(e)} aria-labelledby={`${id}-title`} className="flex flex-col gap-4">
        <fieldset className="m-0 flex flex-col gap-2 border-0 p-0">
          <legend className="mb-2 p-0 font-medium">Type d’événement</legend>
          <div className="flex flex-wrap gap-2">
            {KINDS.map((k) => (
              <label key={k.value} className={cn("flex min-h-9 cursor-pointer items-center gap-2 rounded-md border px-3 has-[:checked]:border-primary has-[:checked]:bg-tint has-[:focus-visible]:outline-2 has-[:focus-visible]:outline-offset-2 has-[:focus-visible]:outline-ring pointer-coarse:min-h-11")}>
                <input type="radio" name={`${id}-kind`} value={k.value} checked={choice === k.value} className="size-4 accent-[var(--primary)] outline-none"
                  onChange={() => { setChoice(k.value); setErrors((x) => ({ ...x, kind: undefined })) }} />
                <span className={k.value !== "other" ? "font-mono text-meta" : undefined}>{k.label}</span>
              </label>
            ))}
          </div>
          {choice === "other" && (
            <div className="flex max-w-xs flex-col gap-1">
              <Label htmlFor={`${id}-other`}>Type personnalisé <span aria-hidden className="text-muted-foreground">*</span></Label>
              <Input id={`${id}-other`} ref={otherRef} name="kind" required value={other} autoComplete="off" autoCapitalize="none" autoCorrect="off" spellCheck={false}
                aria-invalid={errors.kind ? true : undefined} aria-describedby={errors.kind ? `${id}-other-error` : undefined}
                onChange={(e) => { setOther(e.target.value); if (errors.kind) setErrors((x) => ({ ...x, kind: undefined })) }} className="font-mono" />
              {errors.kind && <span id={`${id}-other-error`} className="text-meta text-destructive">{errors.kind}</span>}
            </div>
          )}
        </fieldset>

        <p className="m-0 text-meta [overflow-wrap:anywhere]">
          {!kind ? <span className="text-muted-foreground">Écrivez un type pour voir le workflow qui le traiterait.</span>
            : workflow ? <><span className="text-muted-foreground">Traité par le workflow actif « {String(workflow.name)} ». </span>{fields.length ? <><span className="text-muted-foreground">Champs déclarés dans son schéma : </span><span className="font-mono">{fields.join(", ")}</span></> : <span className="text-muted-foreground">Son schéma ne déclare aucun champ lisible.</span>}</>
              : <span className="text-warn">Aucun workflow actif pour « {kind} » : le serveur répondra que rien ne traite ce type.</span>}
        </p>

        <div className="flex flex-col gap-1">
          <Label htmlFor={`${id}-payload`}>Contenu de l’événement (objet JSON) <span aria-hidden className="text-muted-foreground">*</span></Label>
          <Textarea id={`${id}-payload`} ref={payloadRef} name="payload" required value={payload} spellCheck={false} autoCapitalize="none" autoCorrect="off" rows={6}
            aria-invalid={errors.payload ? true : undefined} aria-describedby={cn(`${id}-payload-hint`, errors.payload && `${id}-payload-error`)}
            onChange={(e) => { setPayload(e.target.value); if (errors.payload) setErrors((x) => ({ ...x, payload: undefined })) }}
            className="min-h-32 resize-y font-mono text-meta" />
          <span id={`${id}-payload-hint`} className="text-meta text-muted-foreground">Un objet { "{ … }" }. Le serveur le vérifie contre le schéma du workflow ; un champ manquant ou mal typé apparaît comme erreur de validation dans la trace.</span>
          {errors.payload && <span id={`${id}-payload-error`} role="alert" className="text-meta text-destructive">{errors.payload}</span>}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <Button type="submit" disabled={event.busy}><PlayIcon aria-hidden />{event.busy ? "Exécution…" : "Exécuter l’événement simulé"}</Button>
          <Button type="button" variant="outline" onClick={format}><BracketsCurlyIcon aria-hidden />Mettre en forme le JSON</Button>
        </div>
        <StatusLine note={event.note} />
      </form>
    </section>
  )
}
