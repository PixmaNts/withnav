import { useState } from "react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import type { ProviderDraft } from "../admin-api"
import { FieldError } from "./parts"

/** The engine's own header rules, checked here so the message sits beside the field. */
const VALID_NAME = /^[A-Za-z0-9_-]{1,100}$/
const validValue = (value: string) => new TextEncoder().encode(value).length <= 4096 && !/\p{Cc}/u.test(value)

/**
 * The extra headers of one connection. A stored value is never read back: a header is kept by name,
 * replaced by a new value or removed, and a new value is not shown again.
 */
export function HeadersEditor({ id, provider, renamed, update }: {
  id: string
  provider: ProviderDraft
  /** The draft no longer matches a saved connection, so stored values cannot be carried over. */
  renamed: boolean
  update: (patch: Partial<ProviderDraft>) => void
}) {
  const [replacing, setReplacing] = useState<string | null>(null)
  const [value, setValue] = useState("")
  const [name, setName] = useState("")
  const [added, setAdded] = useState("")
  const [error, setError] = useState<{ field: "new" | "replace"; text: string } | null>(null)
  const stored = provider.header_names ?? []
  const fresh = provider.headers ?? {}
  const kept = provider.keep_headers ?? stored
  const newNames = Object.keys(fresh).filter((header) => !stored.includes(header))

  /** Writes the two halves back; a set equal to the stored one is no edit at all. */
  const write = (headers: Record<string, string>, keep: string[]) => {
    // A connection that was not read from the state keeps its explicit, possibly empty, set.
    const untouched = provider.header_names !== undefined && keep.length === stored.length && Object.keys(headers).length === 0
    update({
      headers: untouched ? undefined : headers,
      keep_headers: untouched ? undefined : stored.filter((header) => keep.includes(header)),
    })
    setError(null)
  }
  // Header names are case-insensitive on the wire: one name never appears twice.
  const without = (header: string) => Object.fromEntries(Object.entries(fresh).filter(([key]) => key.toLowerCase() !== header.toLowerCase()))
  const set = (header: string, next: string) =>
    write({ ...without(header), [header]: next }, kept.filter((key) => key.toLowerCase() !== header.toLowerCase()))

  const add = () => {
    const header = name.trim()
    if (!VALID_NAME.test(header)) return setError({ field: "new", text: "Un nom d’en-tête contient des lettres, des chiffres, - ou _." })
    if (!validValue(added)) return setError({ field: "new", text: "Valeur trop longue ou contenant un caractère de contrôle." })
    set(header, added)
    setName("")
    setAdded("")
  }
  const replace = (header: string) => {
    if (!validValue(value)) return setError({ field: "replace", text: "Valeur trop longue ou contenant un caractère de contrôle." })
    set(header, value)
    setReplacing(null)
    setValue("")
  }

  const row = (header: string) => {
    const state = header in fresh ? "nouvelle valeur, à enregistrer" : kept.includes(header) ? "valeur conservée" : "sera retiré"
    return (
      <li key={header} className="flex flex-col gap-1.5">
        <div className="flex flex-wrap items-center gap-2">
          <span className="min-w-0 font-mono [overflow-wrap:anywhere]">{header}</span>
          <span className="flex-1 text-meta text-muted-foreground">{state}</span>
          {state === "sera retiré" ? (
            <Button size="sm" variant="outline" aria-label={`Conserver ${header}`} onClick={() => write(fresh, [...kept, header])}>Conserver</Button>
          ) : (
            <>
              <Button size="sm" variant="outline" aria-label={`Remplacer la valeur de ${header}`}
                onClick={() => { setReplacing(header); setValue(""); setError(null) }}>Remplacer</Button>
              <Button size="sm" variant="ghost" aria-label={`Retirer l’en-tête ${header}`}
                onClick={() => write(without(header), kept.filter((key) => key !== header))}>Retirer</Button>
            </>
          )}
        </div>
        {replacing === header && (
          <div className="flex flex-wrap items-end gap-2">
            <Field className="min-w-48 flex-1">
              <FieldLabel htmlFor={`${id}-replace`}>Nouvelle valeur de {header}</FieldLabel>
              <Input id={`${id}-replace`} type="password" autoComplete="off" autoFocus value={value}
                aria-invalid={error?.field === "replace" || undefined}
                onChange={(event: { target: { value: string } }) => setValue(event.target.value)} />
            </Field>
            <Button size="sm" variant="outline" onClick={() => replace(header)}>Valider l’en-tête</Button>
            <Button size="sm" variant="ghost" onClick={() => setReplacing(null)}>Annuler</Button>
            {error?.field === "replace" && <div className="basis-full"><FieldError id={`${id}-replace-error`}>{error.text}</FieldError></div>}
          </div>
        )}
      </li>
    )
  }

  return (
    <div className="flex flex-col gap-2" data-section="provider-headers">
      <span className="font-medium">En-têtes supplémentaires</span>
      <p className="m-0 text-meta text-muted-foreground">Les valeurs enregistrées ne sont jamais affichées.</p>
      {renamed && kept.length > 0 && (
        <p className="m-0 text-meta text-warn" role="status">
          Nouvel identifiant : les valeurs enregistrées ne peuvent pas suivre. Remplacez ou retirez chaque en-tête.
        </p>
      )}
      {stored.length + newNames.length > 0 && <ul className="m-0 flex list-none flex-col gap-2 p-0">{[...stored, ...newNames].map(row)}</ul>}
      <div className="flex flex-wrap items-end gap-2">
        <Field className="min-w-40 flex-1">
          <FieldLabel htmlFor={`${id}-name`}>Nom du nouvel en-tête</FieldLabel>
          <Input id={`${id}-name`} value={name} placeholder="X-Title" aria-invalid={error?.field === "new" || undefined}
            aria-describedby={error?.field === "new" ? `${id}-error` : undefined}
            onChange={(event: { target: { value: string } }) => { setName(event.target.value); setError(null) }} />
        </Field>
        <Field className="min-w-40 flex-1">
          <FieldLabel htmlFor={`${id}-value`}>Valeur du nouvel en-tête</FieldLabel>
          <Input id={`${id}-value`} type="password" autoComplete="off" value={added}
            onChange={(event: { target: { value: string } }) => { setAdded(event.target.value); setError(null) }} />
        </Field>
        <Button size="sm" variant="outline" onClick={add}>Ajouter l’en-tête</Button>
        {error?.field === "new" && <div className="basis-full"><FieldError id={`${id}-error`}>{error.text}</FieldError></div>}
      </div>
    </div>
  )
}
