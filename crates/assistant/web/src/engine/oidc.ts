/**
 * How a round to the identity provider ended, in the words of `End` in `crates/assistant/src/web/sign_in/oidc.rs`. The
 * server sends the browser back to `/#oidc=<word>`: the word only chooses a sentence below, whoever wrote the address.
 */
const ENDS: Record<string, string> = {
  signed_in: "Le fournisseur vous a reconnu, mais ce navigateur n’a pas gardé la connexion. Vérifiez qu’il accepte les cookies de cette page.",
  linked: "Identité liée. L’écran de connexion propose maintenant votre fournisseur.",
  stale: "Cette connexion a expiré, a déjà servi ou a été commencée dans un autre navigateur. Recommencez.",
  denied: "La connexion a été abandonnée ou refusée chez le fournisseur.",
  provider_error: "Le fournisseur a répondu par une erreur. Réessayez. Si cela continue, vérifiez ses réglages dans Administration › Connexion.",
  unreachable: "Le fournisseur ne répond pas. Réessayez plus tard. Un lien marche toujours.",
  client_refused: "Le fournisseur ne reconnaît pas l’assistant. Vérifiez l’identifiant et le secret du client dans Administration › Connexion.",
  identity_refused: "La réponse du fournisseur n’a pas passé les vérifications. Rien n’a été ouvert.",
  not_linked: "Cette identité n’est pas celle liée à l’assistant. Rien n’a été ouvert. Déconnectez-vous chez le fournisseur, puis recommencez avec la bonne.",
  changed: "Les réglages, le mot de passe ou la connexion de ce navigateur ont changé entre-temps. Rien n’a été lié : recommencez.",
  right_over: "Le délai donné par le lien du terminal est passé. Rien n’a été lié : recommencez avec le mot de passe actuel ou un nouveau lien.",
  closed: "La connexion par le fournisseur vient d’être désactivée, ou le secret du client manque.",
}

export type OidcEnd = { ok: boolean; text: string }

let ended: string | null = null

/** Takes the word out of the address bar and the history, for the screen that opens next. */
export function takeOidcEnd(): void {
  if (!location.hash.startsWith("#oidc=")) return
  ended = location.hash.slice("#oidc=".length)
  history.replaceState(history.state, "", location.pathname + location.search)
}

/** The sentence to show, `null` for none. It stays until [`forgetOidcEnd`]: React may draw a screen twice. */
export function oidcEnd(): OidcEnd | null {
  if (ended === null) return null
  return { ok: ended === "linked", text: Object.hasOwn(ENDS, ended) ? ENDS[ended] : "La connexion par le fournisseur a échoué. Réessayez." }
}

export function forgetOidcEnd(): void { ended = null }

/** For a browser that is signed in: nothing to say of a sign-in that worked, and the end of a link is said where it was started. */
export function showOidcEndIfConnected(): void {
  if (ended === "signed_in") ended = null
  else if (ended !== null) history.replaceState(history.state, "", `${location.pathname}${location.search}#administration/connexion`)
}

/** What the owner calls the provider. */
export const providerName = (name?: string | null) => name || "votre fournisseur"
