import { useCallback, useEffect, useRef, useState, type FormEvent, type ReactNode } from "react"
import { Button } from "@/components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Textarea } from "@/components/ui/textarea"
import { Loading } from "../../ui"
import { EngineError } from "../api"
import { getPublicAccess, writePublicAccess, type AdminPublicAccess } from "../admin-api"
import { RestartNote } from "../restart"
import { Banner, FieldError, Group, ReadError, type Notify } from "./parts"
import { describe, explain } from "./shared"

type Draft = { address: string; proxies: string }
type Errors = { address?: string; proxies?: string }

const draftOf = (state: AdminPublicAccess): Draft => ({ address: state.public_origin ?? "", proxies: state.trusted_proxies.join("\n") })
const linesOf = (text: string) => text.split(/[\s,;]+/).filter(Boolean)

/** An address as the browser writes it in its own; one that is not an address is left for the host to refuse. */
function originOf(text: string): string {
  try { return new URL(text).origin } catch { return text }
}

function Command({ children }: { children: ReactNode }) {
  return <pre className="m-0 rounded-md bg-muted px-3 py-2 font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]"><code>{children}</code></pre>
}

/**
 * « Adresse publique et proxy » : the address browsers open and the proxies the host believes, read at the next start. Once
 * it applies, changes are accepted from that address alone: saving one the page is not open at is confirmed first, with the
 * command that comes back.
 */
export function PublicAccessSection({ onSignedOut, notify, onDirty, onSaved, origin = location.origin }: {
  onSignedOut: () => void
  notify: Notify
  onDirty: (dirty: boolean) => void
  /** The settings file changed: what shares its revision has to be read again. */
  onSaved: () => void
  origin?: string
}) {
  const [state, setState] = useState<AdminPublicAccess | null>(null)
  const [draft, setDraft] = useState<Draft>({ address: "", proxies: "" })
  const [loadError, setLoadError] = useState<string | null>(null)
  const [errors, setErrors] = useState<Errors>({})
  const [conflict, setConflict] = useState(false)
  const [asked, setAsked] = useState(false)
  const [busy, setBusy] = useState(false)
  const form = useRef<HTMLFormElement>(null)

  const show = (next: AdminPublicAccess) => {
    setState(next)
    setDraft(draftOf(next))
    setErrors({})
    setConflict(false)
  }
  const read = useCallback(async () => {
    setLoadError(null)
    try {
      show(await getPublicAccess())
    } catch (failure) {
      if (failure instanceof EngineError && failure.status === 401) onSignedOut()
      else setLoadError(describe(failure))
    }
  }, [onSignedOut])
  useEffect(() => { void read() }, [read])

  const saved = state && draftOf(state)
  const dirty = saved !== null && (draft.address !== saved.address || draft.proxies !== saved.proxies)
  useEffect(() => { onDirty(dirty) }, [dirty, onDirty])

  // Where the refused value is, once it is drawn as such and no dialog holds the focus.
  useEffect(() => {
    if (!asked && (errors.address || errors.proxies)) form.current?.querySelector<HTMLElement>("[aria-invalid=true]")?.focus()
  }, [errors, asked])

  if (!state) {
    return loadError
      ? <ReadError title="Impossible de lire l’adresse publique" detail={loadError} onRetry={() => void read()} />
      : <Loading rows={2} label="Adresse publique" />
  }

  const address = draft.address.trim()
  const proxies = linesOf(draft.proxies)
  /** The addresses the page could be opened at once this draft applies. */
  const accepted = address ? [originOf(address)] : state.direct_origins
  const leaves = address !== (state.public_origin ?? "") && !accepted.includes(origin)

  const save = async () => {
    setBusy(true)
    notify(null)
    try {
      show(await writePublicAccess(state.revision, address || null, proxies))
      notify({ tone: "ok", text: "Adresse et proxys enregistrés." })
      onSaved()
    } catch (failure) {
      if (failure instanceof EngineError && failure.status === 401) onSignedOut()
      else if (failure instanceof EngineError && failure.code === "settings_changed") setConflict(true)
      else {
        const fields = failure instanceof EngineError ? failure.fields : []
        const wrong = fields.flatMap(({ path }) => {
          const at = /^\/trusted_proxies\/(\d+)$/.exec(path)
          return at ? [proxies[Number(at[1])]] : []
        })
        const placed: Errors = {
          address: fields.some(({ path }) => path === "/public_origin") ? "Écrivez https:// (ou http://) puis le nom, sans chemin : https://assistant.exemple.fr" : undefined,
          proxies: wrong.length > 0 ? `Refusé : ${wrong.join(", ")}. Écrivez une adresse IP ou une plage comme 172.18.0.0/16, jamais une plage qui couvre toutes les adresses.` : undefined,
        }
        setErrors(placed)
        if (!placed.address && !placed.proxies) notify({ tone: "bad", text: explain(failure).text })
      }
    } finally {
      setAsked(false)
      setBusy(false)
    }
  }
  const submit = (event: FormEvent) => {
    event.preventDefault()
    if (busy || conflict || !dirty) return
    if (leaves) setAsked(true)
    else void save()
  }
  const change = (patch: Partial<Draft>) => {
    setDraft((current) => ({ ...current, ...patch }))
    setErrors((current) => ({ address: "address" in patch ? undefined : current.address, proxies: "proxies" in patch ? undefined : current.proxies }))
  }
  const install = `assistant --home DOSSIER install-service --listen ${state.listen}`
  const held = [
    ...(state.from_command.includes("public_origin") ? [`l’adresse ${state.running.public_origin} (--public-origin)`] : []),
    ...(state.from_command.includes("trusted_proxies") ? [`les proxys ${state.running.trusted_proxies.join(", ")} (--trusted-proxy)`] : []),
  ]

  return (
    <Group title="Adresse publique et proxy" help="Pour ouvrir l’assistant à travers un proxy HTTPS." data-section="admin-public-access">
      <form ref={form} onSubmit={submit} aria-label="Adresse publique et proxy" noValidate className="flex min-w-0 flex-col gap-3 px-4 py-3">
        {conflict && (
          <Banner tone="warn" title="Les réglages ont changé ailleurs."
            actions={<Button type="button" size="sm" variant="outline" onClick={() => void read()}>Recharger l’adresse</Button>}>
            Rien n’a été enregistré : rechargez avant de modifier.
          </Banner>
        )}
        {state.problem && (
          <Banner tone="warn" title="Le fichier contient une valeur refusée.">
            {state.problem}. Enregistrez une valeur correcte, sinon l’assistant ne redémarrera pas sans l’option qui la remplace.
          </Banner>
        )}
        {held.length > 0 && (
          <div className="flex min-w-0 flex-col gap-2 text-meta" data-access-held>
            <p className="m-0 [overflow-wrap:anywhere]">
              La commande de démarrage impose {held.join(" et ")} : elle l’emporte sur ce réglage. Pour que ce réglage serve à nouveau, lancez sur
              la machine, avec le dossier de l’assistant :
            </p>
            <Command>{install} --from-settings --force</Command>
          </div>
        )}
        <Field>
          <FieldLabel htmlFor="public-origin">Adresse publique</FieldLabel>
          <Input id="public-origin" name="public_origin" type="url" inputMode="url" value={draft.address} placeholder="https://assistant.exemple.fr" className="font-mono"
            autoComplete="off" autoCapitalize="none" autoCorrect="off" spellCheck={false} disabled={busy}
            aria-invalid={errors.address ? true : undefined} aria-describedby={errors.address ? "public-origin-help public-origin-error" : "public-origin-help"}
            onChange={(event: { target: { value: string } }) => change({ address: event.target.value })} />
          <p id="public-origin-help" className="m-0 text-meta text-muted-foreground">
            Celle que vous tapez dans le navigateur, sans chemin. L’assistant n’acceptera de changement que depuis elle. Laissez vide sans proxy.
            Avec une adresse publique, l’assistant ne reçoit plus les appels webhook.
          </p>
          {errors.address && <FieldError id="public-origin-error">{errors.address}</FieldError>}
        </Field>
        <Field>
          <FieldLabel htmlFor="trusted-proxies">Proxys de confiance</FieldLabel>
          <Textarea id="trusted-proxies" name="trusted_proxies" value={draft.proxies} placeholder="127.0.0.1" rows={2} className="font-mono"
            autoCapitalize="none" autoCorrect="off" spellCheck={false} disabled={busy}
            aria-invalid={errors.proxies ? true : undefined} aria-describedby={errors.proxies ? "trusted-proxies-help trusted-proxies-error" : "trusted-proxies-help"}
            onChange={(event: { target: { value: string } }) => change({ proxies: event.target.value })} />
          <p id="trusted-proxies-help" className="m-0 text-meta text-muted-foreground">
            L’adresse d’où le proxy se connecte à l’assistant, une par ligne : 127.0.0.1 s’il est sur la même machine, ou une plage comme
            172.18.0.0/16. L’assistant croit ce que ces adresses disent du navigateur : n’y mettez que vos proxys.
          </p>
          {errors.proxies && <FieldError id="trusted-proxies-error">{errors.proxies}</FieldError>}
        </Field>
        {address !== "" && proxies.length === 0 && (
          <p className="m-0 text-meta text-warn">Sans proxy de confiance, tous les navigateurs comptent comme un seul dans la limite de demandes.</p>
        )}
        {state.restart_needed && <p className="m-0" data-applies="restart"><RestartNote /></p>}
        {dirty && (
          <div className="flex flex-wrap justify-end gap-2">
            <Button type="button" size="sm" variant="ghost" disabled={busy} onClick={() => show(state)}>Annuler ce changement</Button>
            <Button type="submit" size="sm" disabled={busy || conflict}>Enregistrer l’adresse et les proxys</Button>
          </div>
        )}
      </form>
      <Dialog open={asked} onOpenChange={(open) => { if (!open && !busy) setAsked(false) }}>
        <DialogContent className="max-h-[calc(100dvh-2rem)] w-[calc(100vw-1.5rem)] max-w-lg overflow-y-auto" data-section="public-access-confirm">
          <DialogHeader>
            <DialogTitle>{address ? `Passer à ${accepted[0]} ?` : "Retirer l’adresse publique ?"}</DialogTitle>
            <DialogDescription className="[overflow-wrap:anywhere]">
              Cette page est ouverte à {origin}. Après le redémarrage, l’assistant refusera tout changement fait d’ici : il faudra l’ouvrir
              à {accepted.join(" ou ")}, et y appairer à nouveau ce navigateur.
            </DialogDescription>
          </DialogHeader>
          <div className="flex min-w-0 flex-col gap-2 text-sm">
            <p className="m-0">Notez ceci avant de continuer. Si la nouvelle adresse ne marche pas, revenez à celle-ci depuis la machine, avec le dossier de l’assistant :</p>
            <Command>{`${install} --public-origin ${origin} --force\nsystemctl --user daemon-reload\nsystemctl --user restart withnav-assistant`}</Command>
            <p className="m-0 text-meta text-muted-foreground">Lancé à la main : ajoutez <code className="font-mono [overflow-wrap:anywhere]">--public-origin {origin}</code> à <code className="font-mono">serve</code>.</p>
          </div>
          <DialogFooter>
            <Button variant="ghost" disabled={busy} autoFocus onClick={() => setAsked(false)}>Ne rien changer</Button>
            <Button disabled={busy} onClick={() => void save()}>Enregistrer cette adresse</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </Group>
  )
}
