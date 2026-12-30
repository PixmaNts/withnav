import { useState } from "react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import type { Provider, ProviderDraft } from "../admin-api"
import { FieldError } from "./parts"

/** The engine's own header rules, checked here so the message sits beside the field. */
const VALID_NAME = /^[A-Za-z0-9_-]{1,100}$/
const validValue = (value: string) => new TextEncoder().encode(value).length <= 4096 && !/\p{Cc}/u.test(value)

/**
 * The extra headers of one connection. A stored value is never read back: a header is kept by name,
 * replaced by a new value or removed, and a new value is not shown again.
 */
export function HeadersEditor({ id, provider, saved, update }: {
  id: string
  provider: ProviderDraft
  /** The saved connection of this identifier; none once renamed, so stored values cannot be carried over. */
  saved: Provider | undefined
  update: (patch: Partial<ProviderDraft>) => void
}) {
  const [replacing, setReplacing] = useState<string | null>(null)
  const [value, setValue] = useState("")
  const [name, setName] = useState("")
  const [added, setAdded] = useState("")
  const [error, setError] = useState<{ field: "new" | "replace"; text: string } | null>(null)
  const headers = provider.headers ?? {}
  const stored = Object.keys(saved?.headers ?? headers).filter((header) => saved !== undefined || headers[header] === null)
  const others = Object.keys(headers).filter((header) => !stored.includes(header))

  /** In name order, as the service writes them: a set equal to the stored one is no edit at all. */
  const write = (next: Record<string, string | null>) => {
    const sorted = Object.entries(next).sort(([a], [b]) => (a < b ? -1 : 1))
    update({ headers: sorted.length ? Object.fromEntries(sorted) : undefined })
    setError(null)
  }
  // Header names are case-insensitive on the wire: one name never appears twice.
  const without = (header: string) => Object.fromEntries(Object.entries(headers).filter(([key]) => key.toLowerCase() !== header.toLowerCase()))
  const set = (header: string, next: string) => write({ ...without(header), [header]: next })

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
    const state = !(header in headers) ? "sera retiré" : headers[header] === null ? "valeur conservée" : "nouvelle valeur, à enregistrer"
    return (
      <li key={header} className="flex flex-col gap-1.5">
        <div className="flex flex-wrap items-center gap-2">
          <span className="min-w-0 font-mono [overflow-wrap:anywhere]">{header}</span>
          <span className="flex-1 text-meta text-muted-foreground">{state}</span>
          {state === "sera retiré" ? (
            <Button size="sm" variant="outline" aria-label={`Conserver ${header}`} onClick={() => write({ ...headers, [header]: null })}>Conserver</Button>
          ) : (
            <>
              <Button size="sm" variant="outline" aria-label={`Remplacer la valeur de ${header}`}
                onClick={() => { setReplacing(header); setValue(""); setError(null) }}>Remplacer</Button>
              <Button size="sm" variant="ghost" aria-label={`Retirer l’en-tête ${header}`}
                onClick={() => write(without(header))}>Retirer</Button>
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
      {!saved && Object.values(headers).includes(null) && (
        <p className="m-0 text-meta text-warn" role="status">
          Nouvel identifiant : les valeurs enregistrées ne peuvent pas suivre. Remplacez ou retirez chaque en-tête.
        </p>
      )}
      {stored.length + others.length > 0 && <ul className="m-0 flex list-none flex-col gap-2 p-0">{[...stored, ...others].map(row)}</ul>}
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
