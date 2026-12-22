import { useEffect, useId, useState, type FormEvent } from "react"
import { UserPlusIcon } from "@phosphor-icons/react"
import { HttpError } from "@withnav/chat"
import { Button } from "@/components/ui/button"
import { Field, FieldDescription, FieldError, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select"
import { Textarea } from "@/components/ui/textarea"
import { getDefinition, personaModels, putDefinition, type DefinitionEdit, type DefinitionView } from "./conversation-client"
import { DEFAULT_PERSONA } from "./persona"
import { MAX_NAME_CHARS, type Named } from "./persona-draft"
import { nameOf } from "./persona-names"

/** The address of the form, `#personas/+nouveau`: no persona's id starts with « + ». */
export const CREATE = "+nouveau"

const ID = /^[a-z0-9_-]{1,64}$/
type Rights = Pick<DefinitionEdit, "tools" | "mcp">
type Fields = { id: string; name: string; description: string; role: string; model: string; root: string; access: string }
const BLANK: Fields = { id: "", name: "", description: "", role: "", model: "", root: "", access: "full" }

/** Every group of `view`, nothing granted: the empty template. */
const noRights = (view: DefinitionView): Rights => ({ tools: view.tools.map((g) => ({ group: g.id, whole: false, granted: [] })), mcp: [] })

/**
 * `view`'s rights for a new persona. `ordinary` is the definition of a persona that is not the Coordinator: a tool or a
 * whole group it may not be granted is the Coordinator's alone, and is left out rather than refused by the host.
 */
function rightsOf(view: DefinitionView, ordinary: DefinitionView): Rights {
  return {
    tools: view.tools.map((g) => {
      const allowed = ordinary.tools.find((o) => o.id === g.id)
      if (g.whole && allowed?.whole_allowed) return { group: g.id, whole: true, granted: [] }
      return { group: g.id, whole: false, granted: g.tools.filter((t) => t.granted && allowed?.tools.some((a) => a.name === t.name && a.available)).map((t) => t.name) }
    }),
    mcp: view.mcp.servers.filter((s) => s.whole || s.granted.length > 0).map((s) => ({ server: s.id, whole: s.whole, tools: s.whole ? [] : s.granted })),
  }
}

/** The host's refusal, as the field it concerns and the owner's words. */
function refusalOf(e: unknown): { field: string; text: string } {
  if (e instanceof HttpError) {
    if (e.reason === "definition_exists") return { field: "persona", text: "Cet identifiant est déjà pris." }
    if (e.reason === "definition_invalid") {
      const path = (e.body as { errors?: { path?: unknown }[] } | null)?.errors?.[0]?.path
      return { field: typeof path === "string" ? path.split("/")[1] ?? "" : "", text: `Refusé : ${e.message}` }
    }
    if (e.status === 0 || e.status >= 500) return { field: "", text: "Résultat inconnu : le persona a peut-être été créé. Rechargez la page avant de recommencer." }
  }
  return { field: "", text: `Non créé : ${e instanceof Error ? e.message : String(e)}` }
}

/**
 * Creates a persona from an empty template or from a copy of another one's definition, through the definition route
 * the Coordinator's drafts are saved with. Everything else (rights, memory, automatic tasks) is edited once it is served.
 */
export function CreatePersona({ ids, onCreated, onUnauthorized }: { ids: string[]; onCreated: () => void; onUnauthorized: () => void }) {
  const at = useId()
  const [fields, setFields] = useState<Fields>(BLANK)
  const [source, setSource] = useState("")
  const [rights, setRights] = useState<Rights | null>(null)
  const [models, setModels] = useState<string[] | null>(null)
  const [readError, setReadError] = useState<string | null>(null)
  const [refusal, setRefusal] = useState<{ field: string; text: string } | null>(null)
  const [busy, setBusy] = useState(false)
  const [created, setCreated] = useState<string | null>(null)
  const ordinary = ids.find((id) => id !== DEFAULT_PERSONA)
  const any = ordinary ?? ids[0]
  useEffect(() => {
    if (!any) return
    let live = true
    personaModels(any, onUnauthorized).then((m) => { if (live) setModels(m.map((x) => x.name)) }, () => { if (live) setModels([]) })
    return () => { live = false }
  }, [any, onUnauthorized])
  useEffect(() => {
    if (!any) return
    let live = true
    setRights(null)
    setReadError(null)
    const read = async () => {
      const reference = await getDefinition(any, onUnauthorized)
      if (!source) { if (live) setRights(noRights(reference)); return }
      const view = source === any ? reference : await getDefinition(source, onUnauthorized)
      if (!live) return
      // Without another persona to compare with, which of the Coordinator's rights may be shared is unknown: none is.
      setRights(ordinary ? rightsOf(view, reference) : noRights(view))
      setFields((f) => ({ ...f, description: view.description, role: view.role, model: view.model.configured ?? "", access: view.access, root: "" }))
    }
    read().catch((e: unknown) => { if (live) setReadError(e instanceof Error ? e.message : String(e)) })
    return () => { live = false }
  }, [source, any, ordinary, onUnauthorized])

  const set = (field: keyof Fields) => (ev: { currentTarget: { value: string } }) => {
    const { value } = ev.currentTarget
    setFields((f) => ({ ...f, [field]: value }))
    setRefusal(null)
  }
  const id = fields.id.trim()
  const badId = id !== "" && !ID.test(id)
  const missing = [id === "" && "l’identifiant", fields.role.trim() === "" && "le rôle"].filter(Boolean)
  const why = missing.length > 0 ? `Il manque : ${missing.join(", ")}.` : badId ? "L’identifiant n’est pas valable." : readError ? "La définition de départ est illisible." : !rights ? "Lecture de la définition de départ…" : null
  const error = (field: string) => (refusal?.field === field ? refusal.text : null)
  const idError = badId ? "Utilisez des minuscules sans accent, chiffres, tirets - ou _, 64 au plus." : error("persona")
  const placed = refusal && ["persona", "name", "description", "role", "model", "root", "access"].includes(refusal.field)

  const submit = async (ev: FormEvent) => {
    ev.preventDefault()
    if (why || !rights || busy) return
    setBusy(true)
    setRefusal(null)
    setCreated(null)
    const name = fields.name.trim()
    const body: DefinitionEdit & Named = {
      revision: "new", ...(name ? { name } : {}), description: fields.description, role: fields.role, model: fields.model || null, access: fields.access, root: fields.root.trim() || null, ...rights,
    }
    try {
      await putDefinition(id, body, onUnauthorized)
      setCreated(id)
      setFields(BLANK)
      setSource("")
      onCreated()
    } catch (e) {
      if (e instanceof HttpError && e.status === 401) return
      setRefusal(refusalOf(e))
    } finally { setBusy(false) }
  }
  const control = (field: keyof Fields, key: string) => ({ id: `${at}-${field}`, value: fields[field], onChange: set(field), "aria-invalid": (error(key) !== null) || undefined })
  return (
    <form aria-labelledby={`${at}-title`} onSubmit={(ev) => void submit(ev)} className="flex min-w-0 max-w-3xl flex-1 flex-col gap-4 px-7 pt-6 pb-12 @max-[40rem]:px-4">
      <div>
        <h1 id={`${at}-title`} className="m-0 font-heading text-title font-semibold tracking-tight">Créer un persona</h1>
        <p className="m-0 mt-1 text-muted-foreground">Il sera servi au prochain démarrage de l’assistant ; ses droits se règlent ensuite sur sa page. Vous pouvez aussi demander un brouillon au Coordinateur.</p>
      </div>
      {created && <p role="status" className="m-0 rounded-lg bg-tint px-3 py-2 text-accent-text">« {created} » est créé. Il apparaîtra ici après le prochain démarrage de l’assistant.</p>}
      <Field className="max-w-md">
        <FieldLabel htmlFor={`${at}-source`}>Partir de</FieldLabel>
        <NativeSelect id={`${at}-source`} className="w-full" value={source} onChange={(ev) => setSource(ev.currentTarget.value)}>
          <NativeSelectOption value="">Un modèle vide, sans aucun outil</NativeSelectOption>
          {ids.map((p) => <NativeSelectOption key={p} value={p}>Une copie de {nameOf(p)}</NativeSelectOption>)}
        </NativeSelect>
        <FieldDescription>Une copie reprend le rôle, le modèle, l’accès et les outils, sauf ceux réservés au Coordinateur. Elle ne reprend ni les conversations, ni la mémoire, ni le dossier, ni les tâches automatiques, et remplace ce que vous avez déjà écrit ci-dessous.</FieldDescription>
        {readError && <FieldError>Définition illisible : {readError}</FieldError>}
      </Field>
      <div className="grid gap-3.5 @min-[40rem]:grid-cols-2">
        <Field>
          <FieldLabel htmlFor={`${at}-id`}>Identifiant</FieldLabel>
          <Input {...control("id", "persona")} aria-invalid={idError !== null || undefined} className="font-mono" autoComplete="off" autoCapitalize="none" spellCheck={false} />
          <FieldDescription>Définitif : il nomme son fichier et son dossier. Par exemple « jardin ».</FieldDescription>
          {idError && <FieldError>{idError}</FieldError>}
        </Field>
        <Field>
          <FieldLabel htmlFor={`${at}-name`}>Nom affiché</FieldLabel>
          <Input {...control("name", "name")} maxLength={MAX_NAME_CHARS} />
          <FieldDescription>Facultatif, et modifiable plus tard.</FieldDescription>
          {error("name") && <FieldError>{error("name")}</FieldError>}
        </Field>
      </div>
      <Field>
        <FieldLabel htmlFor={`${at}-description`}>Description courte</FieldLabel>
        <Input {...control("description", "description")} />
        <FieldDescription>Une ligne, lue par le Coordinateur pour savoir à qui confier une tâche.</FieldDescription>
        {error("description") && <FieldError>{error("description")}</FieldError>}
      </Field>
      <Field>
        <FieldLabel htmlFor={`${at}-role`}>Rôle</FieldLabel>
        <Textarea {...control("role", "role")} className="min-h-48 leading-relaxed" />
        <FieldDescription>Ce qu’il est et ce qu’il fait, à la deuxième personne (« Vous tenez le potager… »). Markdown accepté.</FieldDescription>
        {error("role") && <FieldError>{error("role")}</FieldError>}
      </Field>
      <div className="grid gap-3.5 @min-[40rem]:grid-cols-2">
        <Field>
          <FieldLabel htmlFor={`${at}-model`}>Modèle</FieldLabel>
          <NativeSelect {...control("model", "model")} className="w-full">
            <NativeSelectOption value="">Le modèle par défaut</NativeSelectOption>
            {fields.model && !models?.includes(fields.model) && <NativeSelectOption value={fields.model}>{fields.model}</NativeSelectOption>}
            {models?.map((m) => <NativeSelectOption key={m} value={m}>{m}</NativeSelectOption>)}
          </NativeSelect>
          {error("model") && <FieldError>{error("model")}</FieldError>}
        </Field>
        <Field>
          <FieldLabel htmlFor={`${at}-access`}>Accès</FieldLabel>
          <NativeSelect {...control("access", "access")} className="w-full">
            <NativeSelectOption value="full">Complet</NativeSelectOption>
            <NativeSelectOption value="read-only">Lecture seule</NativeSelectOption>
          </NativeSelect>
          {error("access") && <FieldError>{error("access")}</FieldError>}
        </Field>
      </div>
      <Field>
        <FieldLabel htmlFor={`${at}-root`}>Dossier de travail</FieldLabel>
        <Input {...control("root", "root")} className="font-mono" autoCapitalize="none" spellCheck={false} />
        <FieldDescription>Facultatif : un chemin absolu. Vide, l’assistant lui crée le sien, le seul qu’une suppression efface.</FieldDescription>
        {error("root") && <FieldError>{error("root")}</FieldError>}
      </Field>
      {refusal && !placed && <p role="alert" className="m-0 text-destructive [overflow-wrap:anywhere]">{refusal.text}</p>}
      <div className="flex flex-wrap items-center gap-3">
        <Button type="submit" className="pointer-coarse:min-h-11" disabled={why !== null || busy} aria-describedby={why ? `${at}-why` : undefined}><UserPlusIcon aria-hidden />{busy ? "Création…" : "Créer ce persona"}</Button>
        {why && <p id={`${at}-why`} className="m-0 text-meta text-muted-foreground">{why}</p>}
      </div>
    </form>
  )
}
