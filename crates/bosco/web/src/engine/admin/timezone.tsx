import { useCallback, useState } from "react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Loading } from "../../ui"
import { getAdminTimeZone, writeAdminTimeZone, type AdminTimeZone, type AdminZone } from "../admin-api"
import { Banner, FieldError, Group, ReadError, useSetting, type Notify } from "./parts"
import { explain } from "./shared"
import { setOwnerZone } from "../owner-zone"

/** « UTC+05:30 » for an offset in minutes, as the zone has it now. */
function offsetText(minutes: number) {
  const total = Math.abs(minutes)
  const two = (value: number) => String(value).padStart(2, "0")
  return `UTC${minutes < 0 ? "−" : "+"}${two(Math.floor(total / 60))}:${two(total % 60)}`
}

/** Searched without accents or case, with the underscores of zone names read as spaces. */
const plain = (text: string) => text.toLowerCase().replaceAll("_", " ")

const zoneOf = (state: AdminTimeZone) => state.timezone

/**
 * « Fuseau horaire » : the owner's zone, chosen from every name a schedule accepts. It applies at once; approved
 * schedules keep theirs and the ones that differ are listed. The chosen zone stays listed whatever is searched.
 */
export function TimeZoneSection({ notify, onDirty, onSaved }: {
  notify: Notify
  onDirty: (dirty: boolean) => void
  /** The settings file changed: what shares its revision has to be read again. */
  onSaved: () => void
}) {
  const [search, setSearch] = useState("")
  const [error, setError] = useState<string | null>(null)
  const adopted = useCallback(() => setError(null), [])
  const { state, draft, setDraft, show, read, readError, conflict, busy, dirty, write } = useSetting(getAdminTimeZone, zoneOf, onDirty, adopted)

  if (!state || draft === null) {
    return readError
      ? <ReadError title="Impossible de lire le fuseau horaire" detail={readError} onRetry={() => void read()} />
      : <Loading rows={1} label="Fuseau horaire" />
  }

  const choose = (name: string) => { setDraft(name); setError(null) }
  const save = () => {
    notify(null)
    return write(async () => {
      const next = await writeAdminTimeZone(state.revision, draft)
      show(next)
      notify({ tone: "ok", text: "Fuseau horaire enregistré, appliqué immédiatement." })
      setOwnerZone(next.timezone)
      onSaved()
    }, (failure, moved) => { if (!moved) setError(explain(failure, new Set()).text) })
  }

  const wanted = plain(search.trim())
  const shown: AdminZone[] = state.zones.filter((zone) => zone.name === draft || plain(zone.name).includes(wanted))
  const browser = Intl.DateTimeFormat().resolvedOptions().timeZone
  const suggested = browser !== draft && state.zones.some((zone) => zone.name === browser) ? browser : null

  return (
    <Group title="Fuseau horaire" help="Heures affichées, « aujourd’hui » et nouvelles planifications." data-section="admin-time-zone">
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
          Les workflows déjà approuvés gardent le fuseau écrit dans leur planification.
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
