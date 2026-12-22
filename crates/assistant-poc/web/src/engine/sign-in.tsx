import { useCallback, useEffect, useRef, useState, type FormEvent, type ReactNode } from "react"
import { ArrowClockwiseIcon, LinkSimpleIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Page } from "../app"
import { Callout, H1, Loading, More } from "../ui"
import { EngineError, sessionUnanswered, signInWays, signInWithPassword } from "./api"
import { OriginRefused } from "./origin-refused"
import { EmailField, PasswordField } from "./password-field"
import { passwordMayTravel, type Address } from "./transport"

/** `failed`: the session or the ways could not be read. The link is always open, so it is offered all the same. */
type Ways = { status: "reading" } | { status: "read"; password: boolean } | { status: "failed" }

/**
 * The page of a browser that is not signed in. The link is always a way in; the password is one once the owner turned
 * it on, and only at an address where it may travel. Nothing but the loading state shows before the page knows, so that
 * one screen never flashes before the other. `reopen` starts the page over, to find out who this browser is.
 */
export function PairingPrompt({ problem, reopen = () => location.reload(), address = location }: { problem: string | null; reopen?: () => void; address?: Address }) {
  const [silent] = useState(sessionUnanswered)
  const [ways, setWays] = useState<Ways>({ status: silent ? "failed" : "reading" })
  const safe = passwordMayTravel(address)
  const read = useCallback(() => {
    signInWays().then((open) => setWays({ status: "read", password: open.includes("password") }), () => setWays({ status: "failed" }))
  }, [])
  useEffect(() => { if (!silent) read() }, [silent, read])
  const password = safe && ways.status === "read" && ways.password
  useEffect(() => { document.title = password ? "Se connecter — Assistant" : "Appairer — Assistant WithNav" }, [password])
  // The same markup as while the page looks for its server, just before this.
  if (ways.status === "reading") return <div className="mx-auto max-w-4xl p-4"><Loading rows={3} label="Connexion au serveur" /></div>
  const refused = problem && <Callout tone="bad" title="Appairage refusé"><p className="m-0">{problem}</p></Callout>
  return (
    <div className="flex min-h-dvh items-center justify-center bg-background p-4 text-foreground">
      {password ? (
        <Page className="max-w-md">
          <H1 sub="Avec l’e-mail et le mot de passe choisis dans l’Administration.">Se connecter</H1>
          <OriginRefused />
          {refused}
          <PasswordForm onSignedIn={reopen} onClosed={read} />
          <div className="flex flex-col gap-1 border-t pt-3">
            <More label="Se connecter avec un lien"><LinkSteps /></More>
            <More label="Mot de passe oublié ?">
              <p>Sur la machine de l’assistant, lancez :</p>
              <Command />
              <p>Ouvrez le lien affiché dans ce navigateur, puis, dans les dix minutes, Administration › Connexion : vous y choisissez un nouveau mot de passe sans donner l’ancien.</p>
              <p>Il faut un lien du terminal : après un lien créé depuis un autre appareil, l’ancien est demandé.</p>
            </More>
          </div>
        </Page>
      ) : (
        <Page className="max-w-xl">
          <H1 sub="Ce navigateur n’est pas encore appairé avec l’assistant.">Appairer ce navigateur</H1>
          <OriginRefused />
          {refused}
          <LinkSteps />
          <p className="m-0 text-meta text-muted-foreground">Le lien ne sert qu’une fois.</p>
          {!safe && (
            <p role="note" className="m-0 border-t pt-3 text-muted-foreground">
              Cette page est ouverte en http simple, à une adresse publique ou sous un nom de domaine : un mot de passe y circulerait en clair,
              elle n’en demande donc pas. Si vous en avez activé un, ouvrez l’assistant à son adresse https.
            </p>
          )}
          {ways.status === "failed" && (
            <div className="flex flex-wrap items-center gap-2">
              <p role="status" className="m-0 min-w-0 flex-[1_1_14rem]">{silent ? "Le serveur tarde à répondre : ce navigateur est peut-être déjà connecté." : "Impossible de savoir si une autre façon de se connecter est activée."}</p>
              <Button size="sm" variant="outline" onClick={silent ? reopen : read}><ArrowClockwiseIcon aria-hidden />Réessayer</Button>
            </div>
          )}
        </Page>
      )}
    </div>
  )
}

/** How to get a link: only a browser already connected, or the machine's command line, can make one. */
function LinkSteps() {
  const url = location.origin
  return (
    <ol className="m-0 flex flex-col gap-2 pl-5">
      <li>Depuis un appareil déjà appairé, ouvrez Administration › Appareils, puis « Ajouter un appareil ». Ou, sur la machine de l’assistant, lancez :<Command /></li>
      <li>Ouvrez le lien affiché (<LinkSimpleIcon aria-hidden className="inline size-4" /> <code>{url}/#pair=…</code>) dans ce navigateur, dans les cinq minutes.</li>
    </ol>
  )
}

function Command(): ReactNode {
  return <pre className="mt-1 mb-0 overflow-x-auto rounded-md bg-muted px-3 py-2 font-mono text-meta"><code>assistant pair --url {location.origin}</code></pre>
}

/** Why the server refused, as the owner reads it. */
function refusal(error: unknown): string {
  if (!(error instanceof EngineError)) return `La connexion a échoué (${String(error)}).`
  const again = error.retryAfter ? `Réessayez dans ${error.retryAfter} s.` : "Réessayez dans un instant."
  if (error.status === null) return "Le serveur ne répond pas. Réessayez."
  if (error.status === 401) return "E-mail ou mot de passe incorrect."
  if (error.status === 404) return "Le mot de passe vient d’être désactivé ou changé. Réessayez."
  if (error.code === "rate_limited") return `Trop d’essais à la suite. ${again}`
  if (error.code === "busy") return `Le serveur est occupé. ${again}`
  return `La connexion a échoué (${error.message}).`
}

function PasswordForm({ onSignedIn, onClosed }: { onSignedIn: () => void; onClosed: () => void }) {
  const [email, setEmail] = useState("")
  const [password, setPassword] = useState("")
  const [missing, setMissing] = useState<{ email?: string; password?: string }>({})
  const [refused, setRefused] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const sending = useRef(false)
  const emailField = useRef<HTMLInputElement>(null)
  const passwordField = useRef<HTMLInputElement>(null)

  const submit = async (event: FormEvent) => {
    event.preventDefault()
    if (sending.current) return
    const empty = { email: email.trim() ? undefined : "Saisissez votre e-mail.", password: password ? undefined : "Saisissez votre mot de passe." }
    setMissing(empty)
    setRefused(null)
    if (empty.email || empty.password) return (empty.email ? emailField : passwordField).current?.focus()
    sending.current = true
    setBusy(true)
    try {
      await signInWithPassword(email, password)
      onSignedIn()
    } catch (error) {
      sending.current = false
      setBusy(false)
      setRefused(refusal(error))
      // The password was off just now: this form goes if it still is, and is ready again if it is not.
      if (error instanceof EngineError && error.status === 404) onClosed()
      passwordField.current?.focus()
    }
  }

  return (
    <form method="post" noValidate className="flex flex-col gap-4" aria-busy={busy} onSubmit={(event) => void submit(event)}>
      {refused && <div role="alert"><Callout tone="bad"><p className="m-0">{refused}</p></Callout></div>}
      <EmailField id="email" label="E-mail" field={emailField} value={email} problem={missing.email}
        onChange={(value) => { setEmail(value); setMissing((now) => ({ ...now, email: undefined })) }} />
      <PasswordField id="password" kind="current" label="Mot de passe" field={passwordField} value={password} problem={missing.password}
        onChange={(value) => { setPassword(value); setMissing((now) => ({ ...now, password: undefined })) }} />
      <Button type="submit" className="h-11 w-full" disabled={busy}>{busy ? "Connexion…" : "Se connecter"}</Button>
    </form>
  )
}
