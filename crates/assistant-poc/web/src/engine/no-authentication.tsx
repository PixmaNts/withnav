import { useSyncExternalStore, type ReactNode } from "react"
import { WarningIcon } from "@phosphor-icons/react"
import { Callout } from "../ui"
import { PageHead } from "./admin/parts"

let off = false
const listeners = new Set<() => void>()
const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l) } }

/** Takes what the session route says each time it is read: only the server's owner turns authentication off or on. */
export function setAuthenticationOff(now: boolean) {
  if (now === off) return
  off = now
  listeners.forEach((l) => l())
}
export const useAuthenticationOff = () => useSyncExternalStore(subscribe, () => off, () => false)

const GUIDE = "https://withnav.dev/docs/assistant/fr/sign-in.html#d%C3%A9sactiver-lauthentification-dangereux"

function GuideLink({ children }: { children: ReactNode }) {
  return <a href={GUIDE} target="_blank" rel="noreferrer" className="font-medium underline underline-offset-4">{children}</a>
}

/** Above every screen for as long as authentication is off; nothing closes it. `signOutAsked` answers the sign-out button. */
export function NoAuthenticationNotice({ signOutAsked }: { signOutAsked: boolean }) {
  return (
    <aside aria-label="Authentification désactivée" data-section="no-authentication"
      className="wn-open-notice flex shrink-0 items-start gap-2 border-b-2 border-destructive bg-destructive/12 px-3 pt-[calc(env(safe-area-inset-top)+0.5rem)] pb-2 text-meta text-foreground">
      <WarningIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-destructive" />
      <div className="min-w-0">
        <p className="m-0"><b className="font-semibold">Authentification désactivée.</b> Quiconque atteint cette adresse contrôle l’assistant, ses fichiers et ses secrets. <GuideLink>Comprendre et rétablir</GuideLink></p>
        <p role="status" className="m-0">{signOutAsked && "Rien à déconnecter : l’assistant s’ouvre sans connexion tant que l’authentification est désactivée."}</p>
      </div>
    </aside>
  )
}

/** An Administration screen about signing in, while nobody has to. */
export function NoEffectMeanwhile({ title, sub, children }: { title: string; sub: string; children: ReactNode }) {
  return (
    <div className="flex flex-col gap-4">
      <PageHead title={title} sub={sub} />
      <Callout tone="warn" title="Sans effet tant que l’authentification est désactivée">
        <p className="m-0">{children}</p>
        <p className="m-0"><GuideLink>Rétablir l’authentification</GuideLink></p>
      </Callout>
    </div>
  )
}
