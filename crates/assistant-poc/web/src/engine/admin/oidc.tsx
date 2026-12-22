import { useEffect, useId, useRef, useState, type FormEvent } from "react"
import { CopyIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Callout, Pill } from "../../ui"
import { EngineError } from "../api"
import { checkOidc, linkOidc, saveOidc, turnOidcOff, type AdminOidc } from "../admin-api"
import { Below, PasswordField, described, type TextFieldProps } from "../password-field"
import { Group } from "./parts"
import { describe } from "./shared"

export type Note = { bad: boolean; text: string }

const REFUSED: Record<string, string> = {
  wrong_current_password: "Mot de passe actuel incorrect. Rien n’a changé.",
  rate_limited: "Trop d’essais à la suite. Attendez quelques secondes, puis réessayez.",
  busy: "Le serveur est occupé. Réessayez dans un instant.",
  account_changed: "Les réglages ou le mot de passe ont changé ailleurs entre-temps. Rien n’a été enregistré : vérifiez l’état ci-dessous.",
  plain_http: "Refusé : l’assistant ne prend pas de secret à cette adresse. Rien n’a changé.",
  provider_unreachable: "Le fournisseur ne répond pas. Rien n’a changé. « Vérifier » dit pourquoi.",
  provider_invalid: "Le fournisseur a répondu autre chose que prévu. Rien n’a changé. « Vérifier » dit pourquoi.",
  vault_locked: "Le coffre des secrets est verrouillé. Rien n’a changé.",
  vault_error: "Le coffre des secrets ne peut pas être lu. Rien n’a changé.",
  secret_missing: "Le secret du client n’est plus dans le coffre. Saisissez-le de nouveau, puis enregistrez.",
}
/** A field the server refused, by the problem's path and code. */
const FIELD: Record<string, string> = {
  "/issuer address": "Ce n’est pas une adresse valable. Exemple : https://auth.exemple.fr",
  "/issuer plain_http": "Le fournisseur doit être en https.",
  "/client_id required": "Saisissez l’identifiant du client.",
  "/client_id too_long": "Cet identifiant est trop long.",
  "/client_secret required": "Saisissez le secret du client.",
  "/client_secret too_long": "Ce secret est trop long.",
  "/name name": "Une seule ligne de 40 caractères au plus.",
  "/current_password required": "Saisissez le mot de passe actuel.",
}
const FIELDS = ["/current_password", "/issuer", "/client_id", "/client_secret", "/name"]

/** Why a linked provider signs nobody in. */
const PROBLEM: Record<string, string> = {
  vault_locked: "Le coffre des secrets est verrouillé : l’assistant ne peut pas lire le secret du client. Redonnez-lui sa clé.",
  secret_missing: "Le secret du client n’est plus dans le coffre. Saisissez-le de nouveau ci-dessous, puis enregistrez.",
}

/** What « Vérifier » found. */
const CHECKED: Record<string, string> = {
  address: "Ce n’est pas une adresse valable. Exemple : https://auth.exemple.fr",
  plain_http: "Le fournisseur et les adresses qu’il donne doivent être en https.",
  unreachable: "Le fournisseur ne répond pas. Vérifiez l’adresse, et que la machine de l’assistant peut la joindre.",
  certificate: "La machine de l’assistant ne reconnaît pas le certificat de cette adresse. S’il vient de votre propre autorité, ajoutez celle-ci aux certificats du système.",
  not_a_provider: "Cette adresse répond, mais ce n’est pas celle d’un fournisseur OpenID Connect. Vérifiez le chemin.",
  issuer_differs: "Le fournisseur se présente sous une autre adresse. Recopiez la sienne exactement, barre finale comprise.",
}

function LineField(props: TextFieldProps & { type?: "text" | "url" | "password" }) {
  const { id, label, value, onChange, required = true, type = "text" } = props
  return (
    <Field>
      <FieldLabel htmlFor={id}>{label}</FieldLabel>
      <Input id={id} name={id} type={type} autoComplete="off" autoCapitalize="none" autoCorrect="off" spellCheck={false} required={required} className="h-11"
        value={value} {...described(props)} onChange={(event: { target: { value: string } }) => onChange(event.target.value)} />
      <Below {...props} />
    </Field>
  )
}

/** The callback address, to be copied as it is: a provider compares it letter by letter. */
function CallbackAddress({ value }: { value: string }) {
  const id = useId()
  const field = useRef<HTMLInputElement>(null)
  const [copied, setCopied] = useState(false)
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(value)
      setCopied(true)
    } catch {
      // Browsers give no clipboard to a page served over plain http from another machine.
      field.current?.select()
    }
  }
  return (
    <Field>
      <FieldLabel htmlFor={id}>Adresse de retour à déclarer chez le fournisseur</FieldLabel>
      <div className="flex gap-2">
        <Input ref={field} id={id} readOnly value={value} className="h-11 min-w-0 flex-1 font-mono text-meta" onFocus={(event: { target: HTMLInputElement }) => event.target.select()} />
        <Button type="button" variant="outline" className="h-11" onClick={() => void copy()}><CopyIcon aria-hidden /><span aria-live="polite">{copied ? "Copiée" : "Copier"}</span></Button>
      </div>
    </Field>
  )
}

/**
 * The identity provider's group of Administration › Connexion: its settings, the owner's identity there, and turning it
 * off. `currentNeeded`: the password is on and this browser has to give it. The secret is sent once and never read back. What an action came to is said here, in sight of its button; `quiet` clears what the
 * screen said before.
 */
export function OidcGroup({ oidc, safe, currentNeeded, read, quiet, onSignedOut, leave }: {
  oidc: AdminOidc; safe: boolean; currentNeeded: boolean; read: () => Promise<boolean>; quiet: () => void; onSignedOut: () => void; leave: (url: string) => void
}) {
  const { configured, linked, problem } = oidc
  const [note, setNote] = useState<Note | null>(null)
  const said = useRef<HTMLParagraphElement>(null)
  useEffect(() => { if (note) said.current?.scrollIntoView?.({ block: "nearest" }) }, [note])
  const say = (next: Note | null) => { quiet(); setNote(next) }
  const allowed = safe && oidc.allowed_here
  // `null` shows what is stored, so that a read brings its values in.
  const [typed, setTyped] = useState<{ issuer?: string; client_id?: string; name?: string }>({})
  const issuer = typed.issuer ?? oidc.issuer ?? ""
  const clientId = typed.client_id ?? oidc.client_id ?? ""
  const name = typed.name ?? oidc.name ?? ""
  const [secret, setSecret] = useState("")
  const [current, setCurrent] = useState("")
  const [errors, setErrors] = useState<Record<string, string>>({})
  const [checked, setChecked] = useState<{ problem: string | null; detail: string | null } | null>(null)
  const [busy, setBusy] = useState(false)
  // Set before React draws the disabled buttons: a second click in the same instant finds it.
  const sending = useRef(false)
  const [asked, setAsked] = useState(false)
  const group = useRef<HTMLDivElement>(null)
  const sameClient = configured && issuer.trim() === oidc.issuer && clientId.trim() === oidc.client_id

  const edit = (change: () => void) => { change(); setErrors({}) }
  const refuse = (found: Record<string, string>) => {
    setErrors(found)
    const first = FIELDS.find((path) => found[path])
    if (first) group.current?.querySelector<HTMLInputElement>(`[data-path="${first}"] input`)?.focus()
    return first !== undefined
  }
  const proof = () => (currentNeeded ? { current_password: current } : {})
  const missingProof = (): Record<string, string> => (currentNeeded && !current ? { "/current_password": FIELD["/current_password required"] } : {})

  /** `action` gives the sentence to say once the state was read again, or `null` when the browser leaves. */
  const run = async (action: () => Promise<string | null>) => {
    if (sending.current) return
    sending.current = true
    setBusy(true)
    say(null)
    try {
      const done = await action()
      setCurrent("")
      if (done === null) return
      setTyped({}); setSecret(""); setErrors({}); setAsked(false)
      if (await read()) say({ bad: false, text: done })
    } catch (error) {
      if (!(error instanceof EngineError)) return say({ bad: true, text: `Refusé : ${describe(error)}` })
      if (error.status === 401) return onSignedOut()
      const placed: Record<string, string> = {}
      for (const field of error.fields) {
        // `message` starts with the problem's code.
        const text = FIELD[`${field.path} ${field.message.split(" ")[0]}`]
        if (text) placed[field.path] = text
      }
      if (Object.keys(placed).length > 0) {
        // The right to go without the current password ended first: read again, so that its field shows.
        if (placed["/current_password"] && !currentNeeded) await read()
        refuse(placed)
      } else if (error.unknown) {
        await read()
        say({ bad: true, text: "Issue inconnue : la réponse s’est perdue. Vérifiez l’état ci-dessous avant de recommencer." })
      } else {
        if (error.code === "account_changed") await read()
        say({ bad: true, text: REFUSED[error.code ?? ""] ?? `Refusé : ${describe(error)}` })
      }
    } finally {
      sending.current = false
      setBusy(false)
    }
  }

  const save = (event: FormEvent) => {
    event.preventDefault()
    const found: Record<string, string> = linked ? missingProof() : {}
    if (!issuer.trim()) found["/issuer"] = "Saisissez l’adresse du fournisseur."
    if (!clientId.trim()) found["/client_id"] = FIELD["/client_id required"]
    if (!secret && !sameClient) found["/client_secret"] = FIELD["/client_secret required"]
    if (refuse(found)) return
    const stays = linked && sameClient
    void run(async () => {
      await saveOidc({ issuer: issuer.trim(), client_id: clientId.trim(), client_secret: secret || undefined, name: name.trim() || undefined, ...(linked ? proof() : {}) })
      return stays ? "Réglages enregistrés." : "Réglages enregistrés. Il reste à lier votre identité."
    })
  }
  const check = async () => {
    if (!issuer.trim()) return refuse({ "/issuer": "Saisissez l’adresse du fournisseur." })
    setChecked(null)
    setBusy(true)
    try { setChecked(await checkOidc(issuer.trim())) } catch (error) {
      if (error instanceof EngineError && error.status === 401) return onSignedOut()
      say({ bad: true, text: `Vérification impossible : ${describe(error)}` })
    } finally { setBusy(false) }
  }
  const link = () => {
    if (refuse(missingProof())) return
    void run(async () => { leave(await linkOidc(proof())); return null })
  }
  const off = () => {
    if (refuse(missingProof())) return
    void run(async () => (await turnOidcOff(proof()))
      ? "Fournisseur désactivé. Son secret est resté, chiffré, dans le coffre verrouillé. Il ne sert plus ; il sera remplacé si vous réglez de nouveau un fournisseur."
      : "Fournisseur désactivé.")
  }

  const state = !configured ? { tone: "muted" as const, label: "Désactivé", text: "Facultatif. Pour vous connecter avec le compte que vous avez déjà chez Authelia ou un autre fournisseur." }
    : !linked ? { tone: "warn" as const, label: "À lier", text: "Les réglages sont enregistrés. Personne ne peut encore se connecter ainsi : liez d’abord votre identité." }
    : problem ? { tone: "bad" as const, label: "En panne", text: "Votre identité est liée, mais cette façon de se connecter ne marche pas. Un lien marche toujours." }
    : { tone: "ok" as const, label: "Activé", text: "L’écran de connexion propose votre fournisseur. Seule l’identité liée peut entrer." }

  return (
    <Group title="Fournisseur d’identité (OIDC)" data-section="admin-oidc">
      <div ref={group} className="flex flex-col divide-y">
        <div className="flex flex-col gap-3 px-4 py-3">
          <p className="m-0 flex flex-wrap items-center gap-2"><Pill tone={state.tone}>{state.label}</Pill><span>{state.text}</span></p>
          {note && <p ref={said} role={note.bad ? "alert" : "status"} className={note.bad ? "m-0 text-destructive" : "m-0"}>{note.text}</p>}
          {problem && <Callout tone="bad" title="Pourquoi">
            <p className="m-0">{PROBLEM[problem] ?? "Le coffre des secrets ne peut pas être lu."}</p>
          </Callout>}
          {!allowed && (
            <Callout tone="warn" title="Impossible à cette adresse">
              <p className="m-0">Le secret du client circulerait en clair, ou cette page n’est pas ouverte à l’adresse déclarée de l’assistant. Les conditions sont les mêmes que pour le mot de passe.</p>
            </Callout>
          )}
          {configured && currentNeeded && allowed && (
            <div data-path="/current_password" className="max-w-md">
              <PasswordField id="oidc-current-password" kind="current" label="Mot de passe actuel" value={current} problem={errors["/current_password"]}
                help={linked ? "Demandé pour changer les réglages, lier une autre identité ou désactiver." : "Demandé pour lier votre identité ou désactiver."}
                onChange={(value) => edit(() => setCurrent(value))} />
            </div>
          )}
          {configured && allowed && (
            <div className="flex flex-col items-start gap-2">
              <Button type="button" variant={linked ? "outline" : "default"} className="pointer-coarse:h-11" disabled={busy} onClick={link}>{linked ? "Lier une autre identité" : "Lier mon identité"}</Button>
              <p className="m-0 text-meta text-muted-foreground">
                {linked ? "La nouvelle remplacera l’ancienne ; les autres navigateurs seront déconnectés." : "Vous irez vous connecter chez le fournisseur, puis reviendrez ici."}
              </p>
            </div>
          )}
        </div>
        {allowed && (
          <form method="post" noValidate onSubmit={save} className="flex flex-col gap-4 px-4 py-3" aria-label="Réglages du fournisseur">
            <div className="flex max-w-xl flex-col gap-4">
              {oidc.callback && <CallbackAddress value={oidc.callback} />}
              <div data-path="/issuer" className="flex flex-col gap-2">
                <LineField id="oidc-issuer" type="url" label="Adresse du fournisseur" value={issuer} problem={errors["/issuer"]} help="Par exemple https://auth.exemple.fr"
                  onChange={(value) => edit(() => { setTyped((now) => ({ ...now, issuer: value })); setChecked(null) })} />
                <div><Button type="button" variant="outline" className="pointer-coarse:h-11" disabled={busy} onClick={() => void check()}>Vérifier</Button></div>
                <div role="status">
                  {checked && (checked.problem === null
                    ? <p className="m-0 text-ok">Cette adresse répond bien comme un fournisseur.</p>
                    : <Callout tone="bad">
                        <p className="m-0">{CHECKED[checked.problem] ?? "Cette adresse ne convient pas."}</p>
                        {checked.detail && <p className="m-0 mt-1 font-mono text-meta [overflow-wrap:anywhere]">{checked.detail}</p>}
                      </Callout>)}
                </div>
              </div>
              <div data-path="/client_id">
                <LineField id="oidc-client-id" label="Identifiant du client" value={clientId} problem={errors["/client_id"]} onChange={(value) => edit(() => setTyped((now) => ({ ...now, client_id: value })))} />
              </div>
              <div data-path="/client_secret">
                <LineField id="oidc-client-secret" type="password" label="Secret du client" required={!sameClient} value={secret} problem={errors["/client_secret"]}
                  help={sameClient ? "Laissez vide pour garder celui du coffre." : "Le secret en clair, pas son empreinte. Il va dans le coffre et n’est plus jamais affiché."} onChange={(value) => edit(() => setSecret(value))} />
              </div>
              <div data-path="/name">
                <LineField id="oidc-name" label="Nom affiché (facultatif)" required={false} value={name} problem={errors["/name"]} help="Pour le bouton « Se connecter avec… »." onChange={(value) => edit(() => setTyped((now) => ({ ...now, name: value })))} />
              </div>
              {linked && !sameClient && <p role="note" className="m-0">Avec une autre adresse ou un autre client, il faudra lier de nouveau votre identité.</p>}
              <div><Button type="submit" variant={configured ? "outline" : "default"} className="pointer-coarse:h-11" disabled={busy}>Enregistrer</Button></div>
            </div>
          </form>
        )}
        {configured && (
          <div className="flex flex-col gap-3 px-4 py-3">
            {!allowed && currentNeeded ? (
              <p className="m-0">Pour le désactiver ici, ouvrez l’assistant avec un lien du terminal (<code className="font-mono">assistant pair</code>) : pendant dix minutes, le mot de passe n’est pas demandé.</p>
            ) : asked ? (
              <>
                <p className="m-0">Les réglages, l’identité liée et le secret seront effacés. Les appareils connectés le restent.</p>
                <div className="flex flex-wrap gap-2">
                  <Button type="button" variant="destructive" className="pointer-coarse:h-11" disabled={busy} onClick={off}>Oui, désactiver</Button>
                  <Button type="button" variant="ghost" className="pointer-coarse:h-11" onClick={() => setAsked(false)}>Garder</Button>
                </div>
              </>
            ) : <div><Button type="button" variant="outline" className="pointer-coarse:h-11" disabled={busy} onClick={() => { say(null); setAsked(true) }}>Désactiver</Button></div>}
          </div>
        )}
      </div>
    </Group>
  )
}
