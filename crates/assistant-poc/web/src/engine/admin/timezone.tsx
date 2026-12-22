import { useCallback, useEffect, useState } from "react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Loading } from "../../ui"
import { EngineError } from "../api"
import { getAdminTimeZone, writeAdminTimeZone, type AdminTimeZone, type AdminZone } from "../admin-api"
import { Banner, FieldError, Group, ReadError, type Notify } from "./parts"
import { describe, explain } from "./shared"
import { setOwnerZone } from "../owner-zone"

/** « UTC+05:30 » for an offset in minutes, as the zone has it now. */
function offsetText(minutes: number) {
  const total = Math.abs(minutes)
  const two = (value: number) => String(value).padStart(2, "0")
  return `UTC${minutes < 0 ? "−" : "+"}${two(Math.floor(total / 60))}:${two(total % 60)}`
}

/** Searched without accents or case, with the underscores of zone names read as spaces. */
const plain = (text: string) => text.toLowerCase().replaceAll("_", " ")

/**
 * « Fuseau horaire » : the owner's zone, chosen from every name a schedule accepts. It applies at once; approved
 * schedules keep theirs and the ones that differ are listed. The chosen zone stays listed whatever is searched.
 */
export function TimeZoneSection({ onSignedOut, notify, onDirty, onSaved }: {
  onSignedOut: () => void
  notify: Notify
  onDirty: (dirty: boolean) => void
  /** The settings file changed: what shares its revision has to be read again. */
  onSaved: () => void
}) {
  const [state, setState] = useState<AdminTimeZone | null>(null)
  const [draft, setDraft] = useState("")
  const [search, setSearch] = useState("")
  const [loadError, setLoadError] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [conflict, setConflict] = useState(false)
  const [busy, setBusy] = useState(false)

  const read = useCallback(async () => {
    setLoadError(null)
    try {
      const next = await getAdminTimeZone()
      setState(next)
      setDraft(next.timezone)
      setConflict(false)
      setError(null)
    } catch (failure) {
      if (failure instanceof EngineError && failure.status === 401) onSignedOut()
      else setLoadError(describe(failure))
    }
  }, [onSignedOut])

  useEffect(() => { void read() }, [read])

  const dirty = state !== null && draft !== state.timezone
  useEffect(() => { onDirty(dirty) }, [dirty, onDirty])

  if (!state) {
    return loadError
      ? <ReadError title="Impossible de lire le fuseau horaire" detail={loadError} onRetry={() => void read()} />
      : <Loading rows={1} label="Fuseau horaire" />
  }

  const choose = (name: string) => { setDraft(name); setError(null) }
  const save = async () => {
    setBusy(true)
    notify(null)
    try {
      const next = await writeAdminTimeZone(state.revision, draft)
      setState(next)
      setDraft(next.timezone)
      setError(null)
      notify({ tone: "ok", text: "Fuseau horaire enregistré, appliqué immédiatement." })
      setOwnerZone(next.timezone)
      onSaved()
    } catch (failure) {
      if (failure instanceof EngineError && failure.status === 401) {
        onSignedOut()
      } else if (failure instanceof EngineError && failure.code === "settings_changed") {
        setConflict(true)
      } else {
        setError(explain(failure, new Set()).text)
      }
    } finally {
      setBusy(false)
    }
  }

  const wanted = plain(search.trim())
  const shown: AdminZone[] = state.zones.filter((zone) => zone.name === draft || plain(zone.name).includes(wanted))
  const browser = Intl.DateTimeFormat().resolvedOptions().timeZone
  const suggested = browser !== draft && state.zones.some((zone) => zone.name === browser) ? browser : null

  return (
    <Group title="Fuseau horaire" help="Heures calmes, résumé du matin, « aujourd’hui » et nouvelles planifications." data-section="admin-time-zone">
      <div className="flex min-w-0 flex-col gap-3 px-4 py-3">
        {conflict && (
          <Banner tone="warn" title="Les réglages ont changé ailleurs."
            actions={<Button size="sm" variant="outline" onClick={() => void read()}>Recharger le fuseau</Button>}>
            Rien n’a été enregistré : rechargez avant de choisir.
          </Banner>
        )}
        <div className="flex flex-wrap items-end gap-2.5">
          <Field className="min-w-0 flex-[1_1_12rem]">
            <FieldLabel htmlFor="time-zone-search">Chercher un fuseau</FieldLabel>
            <Input id="time-zone-search" type="search" value={search} placeholder="Tokyo, New York…"
              onChange={(event: { target: { value: string } }) => setSearch(event.target.value)} />
          </Field>
          <Field className="min-w-0 flex-[2_1_16rem]">
            <FieldLabel htmlFor="time-zone">Fuseau horaire</FieldLabel>
            <select id="time-zone" value={draft} disabled={busy} aria-describedby={error ? "time-zone-error" : undefined}
              className="h-9 w-full min-w-0 rounded-md border border-input bg-background px-2 text-sm pointer-coarse:min-h-11"
              onChange={(event) => choose(event.target.value)}>
              {shown.map((zone) => <option key={zone.name} value={zone.name}>{`${zone.name} (${offsetText(zone.offset_minutes)})`}</option>)}
            </select>
            {error && <FieldError id="time-zone-error">{error}</FieldError>}
          </Field>
        </div>
        {(suggested || dirty) && (
          <div className="flex flex-wrap gap-2">
            {dirty && <Button size="sm" disabled={busy || conflict} onClick={() => void save()}>Enregistrer le fuseau</Button>}
            {suggested && (
              <Button size="sm" variant="outline" className="h-auto max-w-full whitespace-normal" onClick={() => choose(suggested)}>
                Choisir {suggested}, le fuseau de ce navigateur
              </Button>
            )}
          </div>
        )}
        <p className="m-0 text-meta text-muted-foreground">
          Les workflows déjà approuvés gardent le fuseau écrit dans leur planification. Le résumé du matin part au plus une
          fois par date : après un changement vers l’ouest, une date déjà servie ne l’est pas de nouveau ; vers l’est, une
          date dont l’heure est passée est servie aussitôt.
        </p>
        {state.differing.length > 0 && (
          <div className="text-sm" data-zone-differing>
            <p className="m-0">Workflows actifs planifiés dans un autre fuseau :</p>
            <ul className="m-0 mt-1 flex flex-col gap-1 pl-5">
              {state.differing.map((workflow) => <li key={workflow.id} className="break-all">{workflow.id} : {workflow.timezone}</li>)}
            </ul>
          </div>
        )}
      </div>
    </Group>
  )
}
