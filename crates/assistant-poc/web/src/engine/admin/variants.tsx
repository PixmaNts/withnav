import { useState } from "react"
import { PlusIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { FieldError } from "./parts"

type Variants = Record<string, Record<string, unknown>>

/** The variant being written: `from` is its name before the edit, absent for a new one. */
type Editing = { from?: string; name: string; effort: string; json: string }

const EFFORT = "reasoning_effort"

function editingOf(name: string, body: Record<string, unknown>): Editing {
  // Only a text effort fits the simple field; any other shape stays in the JSON, where nothing is lost.
  const { [EFFORT]: effort, ...rest } = body
  const simple = typeof effort === "string"
  const other = simple ? rest : body
  return { from: name, name, effort: simple ? effort : "", json: Object.keys(other).length ? JSON.stringify(other, null, 2) : "" }
}

function parseObject(text: string): Record<string, unknown> | null {
  if (!text.trim()) return {}
  try {
    const value: unknown = JSON.parse(text)
    return value && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : null
  } catch {
    return null
  }
}

/** The variants of one model: named request settings that a role or the model's default picks. */
export function VariantsEditor({ variants = {}, generated, usersOf, onChange }: {
  variants?: Variants
  /** The connection's catalogue provides the effort variants as long as the model declares none. */
  generated?: boolean
  /** Who uses the variant of this name: a used one is neither removed nor renamed. */
  usersOf: (name: string) => string[]
  onChange: (next: Variants | undefined) => void
}) {
  const [editing, setEditing] = useState<Editing | null>(null)
  const [error, setError] = useState<{ field: "name" | "json" | "list"; text: string } | null>(null)
  const emit = (next: Variants) => onChange(Object.keys(next).length ? next : undefined)
  const open = (next: Editing | null) => { setEditing(next); setError(null) }
  const used = (name: string, users: string[]) => `La variante ${name} est utilisée par ${users.join(", ")}. Changez d’abord ce choix.`

  const remove = (name: string) => {
    const users = usersOf(name)
    if (users.length) {
      setError({ field: "list", text: used(name, users) })
      return
    }
    const next = { ...variants }
    delete next[name]
    emit(next)
    open(null)
  }

  const apply = () => {
    if (!editing) return
    const { from, effort, json } = editing
    const name = editing.name.trim()
    const refuse = (field: "name" | "json", text: string) => setError({ field, text })
    if (!name || name.length > 40) return refuse("name", "Un nom de 1 à 40 caractères est requis.")
    if (name !== from && name in variants) return refuse("name", `La variante ${name} existe déjà.`)
    if (from !== undefined && name !== from && usersOf(from).length) return refuse("name", used(from, usersOf(from)))
    const other = parseObject(json)
    if (!other) return refuse("json", "Saisissez un objet JSON valide, par exemple {\"verbosity\": \"low\"}.")
    const body = effort.trim() ? { ...other, [EFFORT]: effort.trim() } : other
    // Rebuilt in place, so a renamed variant keeps its position.
    emit(from === undefined
      ? { ...variants, [name]: body }
      : Object.fromEntries(Object.entries(variants).map(([key, value]) => (key === from ? [name, body] : [key, value]))))
    open(null)
  }

  const set = (patch: Partial<Editing>) => { setEditing((current) => current && { ...current, ...patch }); setError(null) }

  return (
    <div className="flex flex-col gap-2" data-section="model-variants">
      <span className="font-medium">Variantes</span>
      {generated && (
        <p className="m-0 text-meta text-warn">
          Le catalogue OmniRoute fournit les variantes d’effort de ce modèle. Dès que vous en ajoutez une, toutes les variantes d’effort du
          catalogue disparaissent : recréez celles dont vous avez besoin.
        </p>
      )}
      <ul className="m-0 flex list-none flex-col gap-1 p-0">
        {Object.entries(variants).map(([name, body]) => (
          <li key={name} className="flex flex-wrap items-center gap-2">
            <span className="min-w-0 flex-1 truncate font-mono">{name}</span>
            <Button size="sm" variant="outline" aria-label={`Modifier la variante ${name}`} onClick={() => open(editingOf(name, body))}>Modifier</Button>
            <Button size="sm" variant="ghost" aria-label={`Retirer la variante ${name}`} onClick={() => remove(name)}>Retirer</Button>
          </li>
        ))}
      </ul>
      {error?.field === "list" && <FieldError id="variant-list-error">{error.text}</FieldError>}
      {editing ? (
        <form className="flex flex-col gap-2 rounded-lg bg-muted/50 p-2.5" aria-label="Variante" onSubmit={(event) => { event.preventDefault(); apply() }}>
          <Field>
            <FieldLabel htmlFor="variant-name">Nom de la variante</FieldLabel>
            <Input id="variant-name" value={editing.name} autoFocus aria-invalid={error?.field === "name" || undefined}
              aria-describedby={error?.field === "name" ? "variant-error" : undefined}
              onChange={(event: { target: { value: string } }) => set({ name: event.target.value })} />
          </Field>
          <Field>
            <FieldLabel htmlFor="variant-effort">Effort de raisonnement</FieldLabel>
            <Input id="variant-effort" value={editing.effort} list="variant-efforts" placeholder="low, medium, high…"
              onChange={(event: { target: { value: string } }) => set({ effort: event.target.value })} />
            <datalist id="variant-efforts">{["minimal", "low", "medium", "high"].map((effort) => <option key={effort} value={effort} />)}</datalist>
          </Field>
          <details open={editing.json ? true : undefined}>
            <summary className="inline-flex min-h-7 items-center text-sm font-medium pointer-coarse:min-h-11">Réglages avancés</summary>
            <Field className="pt-2">
              <FieldLabel htmlFor="variant-json">Autres réglages (JSON)</FieldLabel>
              <textarea id="variant-json" rows={5} spellCheck={false} value={editing.json}
                className="w-full min-w-0 rounded-md border bg-background p-2 font-mono text-sm pointer-coarse:text-base"
                aria-invalid={error?.field === "json" || undefined} aria-describedby={error?.field === "json" ? "variant-error" : undefined}
                onChange={(event) => set({ json: event.target.value })} />
            </Field>
          </details>
          {error && error.field !== "list" && <FieldError id="variant-error">{error.text}</FieldError>}
          <div className="flex flex-wrap gap-2">
            <Button size="sm" type="submit">Valider la variante</Button>
            <Button size="sm" type="button" variant="ghost" onClick={() => open(null)}>Annuler</Button>
          </div>
        </form>
      ) : (
        <Button size="sm" variant="outline" className="self-start" onClick={() => open({ name: "", effort: "", json: "" })}>
          <PlusIcon aria-hidden />Ajouter une variante
        </Button>
      )}
    </div>
  )
}
