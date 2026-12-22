import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from "react"
import { Button } from "@/components/ui/button"
import { Callout, Loading, Pill, plural } from "../../ui"
import { EngineError } from "../api"
import { NoEffectMeanwhile, useAuthenticationOff } from "../no-authentication"
import { getSignIn, setSignInPassword, turnPasswordOff, type AdminPassword, type AdminSignIn } from "../admin-api"
import { forgetOidcEnd, oidcEnd } from "../oidc"
import { EmailField, PasswordField } from "../password-field"
import { passwordMayTravel, type Address } from "../transport"
import { OidcGroup, type Note } from "./oidc"
import { Group, PageHead } from "./parts"
import { describe } from "./shared"

/** The server's own limit (`password.rs`), checked here first so that the answer is immediate. */
const MIN_CHARS = 12

const REFUSED: Record<string, string> = {
  wrong_current_password: "Mot de passe actuel incorrect. Rien n’a changé.",
  rate_limited: "Trop d’essais à la suite. Attendez quelques secondes, puis réessayez.",
  busy: "Le serveur est occupé. Réessayez dans un instant.",
  account_changed: "Le compte a changé ailleurs entre-temps. Rien n’a été enregistré : vérifiez l’état ci-dessous.",
  plain_http: "Refusé : l’assistant ne prend pas de mot de passe à cette adresse. Rien n’a changé.",
}
/** A field the server refused, by the problem's path and code. */
const FIELD: Record<string, string> = {
  "/email email": "Cette adresse e-mail n’est pas valable.",
  "/password too_short": `${MIN_CHARS} caractères au moins.`,
  "/password too_long": "Ce mot de passe est trop long : 1 024 octets au plus.",
  "/current_password required": "Saisissez le mot de passe actuel.",
}

const SUB = "Les façons d’ouvrir l’assistant dans un navigateur."

export function SignInScreen(props: { onSignedOut: () => void; address?: Address; leave?: (url: string) => void }) {
  if (!useAuthenticationOff()) return <SignIn {...props} />
  return (
    <NoEffectMeanwhile title="Connexion" sub={SUB}>
      Personne n’a besoin de lien, de mot de passe ni de fournisseur : les changer ici n’aurait aucun effet. Ce que vous aviez réglé est gardé, et resservira quand vous la rétablirez.
    </NoEffectMeanwhile>
  )
}

/**
 * Administration › Connexion: the ways to open the assistant in a browser. The link is always there; each other way is
 * a group of its own, that the owner turns on, sets up and turns off. The e-mail is never shown: the server does not
 * give it back. `leave` takes the browser to the identity provider.
 */
function SignIn({ onSignedOut, address = location, leave = (url) => location.assign(url) }: { onSignedOut: () => void; address?: Address; leave?: (url: string) => void }) {
  const [state, setState] = useState<AdminSignIn | null>(null)
  const password = state?.password
  // Back from the provider, where this screen sent the browser to link an identity.
  const [note, setNote] = useState<Note | null>(() => { const end = oidcEnd(); return end && { bad: !end.ok, text: end.text } })
  useEffect(forgetOidcEnd, [])
  const [unread, setUnread] = useState(false)

  const read = useCallback(async () => {
    try {
      setState(await getSignIn())
      setUnread(false)
      return true
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) onSignedOut()
      else { setUnread(true); setNote({ bad: true, text: `Lecture impossible : ${describe(error)}` }) }
      return false
    }
  }, [onSignedOut])
  useEffect(() => { void read() }, [read])

  return (
    <div className="flex flex-col gap-4" data-section="admin-sign-in">
      <PageHead title="Connexion" sub={SUB} />
      {note && <p role={note.bad ? "alert" : "status"} className={note.bad ? "m-0 text-destructive" : "m-0"}>{note.text}</p>}
      <Group title="Lien à usage unique">
        <div className="flex flex-col gap-1 px-4 py-3">
          <p className="m-0">Toujours possible. Pour un autre appareil : <a href="#administration/appareils" className="text-info underline underline-offset-4">Appareils</a>, puis « Ajouter un appareil ».</p>
          <p className="m-0 text-muted-foreground">Sur la machine de l’assistant, <code className="font-mono">assistant pair</code> donne un lien même si aucun navigateur n’est connecté.</p>
        </div>
      </Group>
      {!state && !unread && <Loading rows={2} label="Connexion" />}
      {!state && unread && <div><Button size="sm" onClick={() => { setNote(null); setUnread(false); void read() }}>Réessayer</Button></div>}
      {password && <PasswordGroup password={password} safe={passwordMayTravel(address)} read={read} say={setNote} onSignedOut={onSignedOut} />}
      {state && <OidcGroup oidc={state.oidc} safe={passwordMayTravel(address)} currentNeeded={state.password.current_password_needed} read={read} quiet={() => setNote(null)} onSignedOut={onSignedOut} leave={leave} />}
    </div>
  )
}

/** The time left to use the terminal's right, as one would say it. */
const timeLeft = (ms: number) => (ms < 60_000 ? "moins d’une minute" : plural(Math.floor(ms / 60_000), "minute"))

/** `safe`: the page's own address may carry a password. The server says the same of the address it was asked at. */
function PasswordGroup({ password, safe, read, say, onSignedOut }: { password: AdminPassword; safe: boolean; read: () => Promise<boolean>; say: (note: Note | null) => void; onSignedOut: () => void }) {
  const { on } = password
  const allowed = safe && password.allowed_here
  // Counted from the last read. The server counts too: this only shows the field in time.
  const [now, setNow] = useState(() => Date.now())
  const until = useMemo(() => (password.replace_seconds_left === null ? null : Date.now() + password.replace_seconds_left * 1000), [password])
  const left = until === null ? 0 : Math.max(0, until - now)
  const currentNeeded = password.current_password_needed || (on && left === 0)
  const ticking = left > 0
  useEffect(() => {
    if (!ticking) return
    const clock = window.setInterval(() => setNow(Date.now()), 1000)
    return () => window.clearInterval(clock)
  }, [ticking])
  const [email, setEmail] = useState("")
  const [next, setNext] = useState("")
  const [current, setCurrent] = useState("")
  const [errors, setErrors] = useState<Record<string, string>>({})
  const [busy, setBusy] = useState(false)
  // Set before React draws the disabled button: a second submit in the same instant finds it.
  const sending = useRef(false)
  const [asked, setAsked] = useState(false)
  const form = useRef<HTMLFormElement>(null)

  const clear = () => { setEmail(""); setNext(""); setCurrent(""); setErrors({}); setAsked(false) }
  const refuse = (found: Record<string, string>) => {
    setErrors(found)
    const first = ["/email", "/current_password", "/password"].find((path) => found[path])
    if (first) form.current?.querySelector<HTMLInputElement>(`[data-path="${first}"] input`)?.focus()
  }
  /** `done` is the sentence said once the action succeeded and the state was read again. */
  const run = async (action: () => Promise<string>) => {
    if (sending.current) return
    sending.current = true
    setBusy(true)
    say(null)
    try {
      const done = await action()
      clear()
      if (await read()) say({ bad: false, text: done })
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) return onSignedOut()
      const code = error instanceof EngineError ? error.code ?? "" : ""
      const placed: Record<string, string> = {}
      if (error instanceof EngineError) for (const field of error.fields) {
        // `message` starts with the problem's code.
        const text = FIELD[`${field.path} ${field.message.split(" ")[0]}`]
        if (text) placed[field.path] = text
      }
      if (Object.keys(placed).length > 0) {
        // The right to go without the current password ended first: read again, so that its field shows.
        if (placed["/current_password"] && !currentNeeded) await read()
        refuse(placed)
      }
      else if (error instanceof EngineError && error.unknown) {
        await read()
        say({ bad: true, text: "Issue inconnue : la réponse s’est perdue. Vérifiez l’état ci-dessous avant de recommencer." })
      } else {
        if (code === "account_changed") await read()
        say({ bad: true, text: REFUSED[code] ?? `Refusé : ${describe(error)}` })
      }
    } finally {
      sending.current = false
      setBusy(false)
    }
  }

  const save = (event: FormEvent) => {
    event.preventDefault()
    if (busy) return
    const found: Record<string, string> = {}
    if (!on && !email.trim()) found["/email"] = "Saisissez une adresse e-mail."
    if (currentNeeded && !current) found["/current_password"] = FIELD["/current_password required"]
    if ([...next].length < MIN_CHARS) found["/password"] = FIELD["/password too_short"]
    refuse(found)
    if (Object.keys(found).length > 0) return
    void run(async () => {
      const gone = await setSignInPassword({ email: email.trim() || undefined, password: next, current_password: currentNeeded ? current : undefined })
      if (!on) return "Mot de passe activé : un navigateur peut maintenant se connecter avec cet e-mail et ce mot de passe."
      return `Mot de passe changé. ${gone === 0 ? "Aucun autre appareil n’était connecté." : `${plural(gone, "appareil déconnecté", "appareils déconnectés")}.`}`
    })
  }

  const currentField = (label: string) => (
    <div data-path="/current_password">
      <PasswordField id="current-password" kind="current" label={label} value={current} problem={errors["/current_password"]} onChange={(value) => { setCurrent(value); setErrors({}) }} />
    </div>
  )

  return (
    <Group title="E-mail et mot de passe" data-section="admin-password">
      <div className="flex flex-col gap-3 px-4 py-3">
        <p className="m-0 flex flex-wrap items-center gap-2">
          <Pill tone={on ? "ok" : "muted"}>{on ? "Activé" : "Désactivé"}</Pill>
          <span>{on ? "L’écran de connexion demande votre e-mail et votre mot de passe. Un lien marche aussi." : "Facultatif. Pour vous connecter d’un nouveau navigateur sans demander un lien."}</span>
        </p>
        {!allowed && (
          <Callout tone="warn" title={on ? "Le mot de passe ne sert pas à cette adresse" : "Impossible à cette adresse"}>
            {safe ? (
              <p className="m-0">
                Cette page n’est pas ouverte à l’adresse déclarée de l’assistant, ou celle-ci est en http simple. Ouvrez-la à l’adresse
                donnée à <code className="font-mono">--public-origin</code> ou, sans elle, à <code className="font-mono">--listen</code>.
                Derrière un proxy, vérifiez aussi qu’il transmet l’en-tête <code className="font-mono">Host</code> et, si vous l’avez déclaré
                comme proxy de confiance, qu’il envoie <code className="font-mono">X-Forwarded-Proto: https</code>.
              </p>
            ) : (
              <p className="m-0">
                Cette page est ouverte en http simple, à une adresse publique ou sous un nom de domaine : le mot de passe y circulerait en clair.
                Ouvrez l’assistant en https, derrière un proxy, avec <code className="font-mono [overflow-wrap:anywhere]">assistant serve --public-origin https://VOTRE_ADRESSE</code>.
                Ou faites-le écouter sur une adresse privée ou Tailscale.
              </p>
            )}
          </Callout>
        )}
        {allowed && !asked && (
          <form ref={form} method="post" noValidate onSubmit={save} className="flex max-w-md flex-col gap-4" aria-label={on ? "Changer le mot de passe" : "Activer le mot de passe"}>
            {on && !currentNeeded && <p className="m-0">Ce navigateur a été ouvert par un lien du terminal : vous pouvez choisir un nouveau mot de passe, ou le désactiver, sans donner l’ancien, une seule fois. Il vous reste {timeLeft(left)}.</p>}
            {on && currentNeeded && (
              <>
                {currentField("Mot de passe actuel")}
                <p className="m-0 text-meta text-muted-foreground">
                  Vous l’avez oublié ? Sur la machine de l’assistant, lancez <code className="font-mono">assistant pair</code> et ouvrez le lien dans
                  ce navigateur : vous aurez dix minutes pour en choisir un autre sans donner l’ancien.
                </p>
              </>
            )}
            <div data-path="/email">
              <EmailField id="email" label={on ? "Nouvel e-mail (facultatif)" : "E-mail"} required={!on} value={email} problem={errors["/email"]}
                help={on ? "Laissez vide pour garder le même." : "Il sert d’identifiant : aucun message n’y est envoyé."} onChange={(value) => { setEmail(value); setErrors({}) }} />
            </div>
            <div data-path="/password">
              <PasswordField id="new-password" kind="new" label={on ? "Nouveau mot de passe" : "Mot de passe"} value={next} problem={errors["/password"]}
                help={`${MIN_CHARS} caractères au moins. Une phrase convient, espaces compris.`} onChange={(value) => { setNext(value); setErrors({}) }} />
            </div>
            {on && <p className="m-0 text-muted-foreground">Changer le mot de passe garde ce navigateur, déconnecte les autres et annule les liens en attente.</p>}
            <div><Button type="submit" className="pointer-coarse:h-11" disabled={busy}>{on ? "Changer le mot de passe" : "Activer"}</Button></div>
          </form>
        )}
      </div>
      {on && (
        <div className="flex flex-col gap-3 px-4 py-3">
          {!allowed && currentNeeded ? (
            <p className="m-0">Pour le désactiver ici, ouvrez l’assistant avec un lien du terminal (<code className="font-mono">assistant pair</code>) : pendant dix minutes, l’ancien mot de passe n’est pas demandé.</p>
          ) : asked ? (
            <form ref={form} method="post" noValidate className="flex max-w-md flex-col gap-3" aria-label="Désactiver le mot de passe" onSubmit={(event) => {
              event.preventDefault()
              if (busy) return
              if (currentNeeded && !current) return refuse({ "/current_password": FIELD["/current_password required"] })
              void run(async () => { await turnPasswordOff(currentNeeded ? current : undefined); return "Mot de passe désactivé." })
            }}>
              <p className="m-0">L’e-mail et le mot de passe seront effacés. Les appareils connectés le restent ; pour en ajouter un, il faudra un lien, ou votre fournisseur d’identité s’il est activé.</p>
              {currentNeeded && currentField("Mot de passe actuel, pour désactiver")}
              <div className="flex flex-wrap gap-2">
                <Button type="submit" variant="destructive" className="pointer-coarse:h-11" disabled={busy}>Oui, désactiver</Button>
                <Button type="button" variant="ghost" className="pointer-coarse:h-11" onClick={clear}>Garder</Button>
              </div>
            </form>
          ) : <div><Button variant="outline" className="pointer-coarse:h-11" disabled={busy} onClick={() => { clear(); say(null); setAsked(true) }}>Désactiver</Button></div>}
        </div>
      )}
    </Group>
  )
}
