import { EngineError } from "../api"
import { describe } from "./shared"

/** What the Connexion screen says at its top or beside a button. */
export type Note = { bad: boolean; text: string }

/** The refusals both changes word the same way; each screen adds its own. */
const REFUSED: Record<string, string> = {
  wrong_current_password: "Mot de passe actuel incorrect. Rien n’a changé.",
  rate_limited: "Trop d’essais à la suite. Attendez quelques secondes, puis réessayez.",
  busy: "Le serveur est occupé. Réessayez dans un instant.",
}

/**
 * Answers a change of the password or of the identity provider that failed: the refused fields are placed, else one
 * sentence is said. The state is read again whenever it may no longer be what the screen shows.
 */
export async function answerRefusedChange(error: unknown, screen: {
  /** The screen's sentence for a refused field, by « path code ». */
  fields: Record<string, string>
  /** The screen's sentence for a refusal, by its code. */
  refused: Record<string, string>
  currentNeeded: boolean
  read: () => Promise<unknown>
  place: (errors: Record<string, string>) => void
  say: (note: Note) => void
  onSignedOut: () => void
}) {
  const known = error instanceof EngineError ? error : null
  if (known?.status === 401) return screen.onSignedOut()
  const placed: Record<string, string> = {}
  for (const field of known?.fields ?? []) {
    // `message` starts with the problem's code.
    const text = screen.fields[`${field.path} ${field.message.split(" ")[0]}`]
    if (text) placed[field.path] = text
  }
  if (Object.keys(placed).length > 0) {
    // The right to go without the current password ended first: read again, so that its field shows.
    if (placed["/current_password"] && !screen.currentNeeded) await screen.read()
    screen.place(placed)
  } else if (known?.unknown) {
    await screen.read()
    screen.say({ bad: true, text: "Issue inconnue : la réponse s’est perdue. Vérifiez l’état ci-dessous avant de recommencer." })
  } else {
    if (known?.code === "account_changed") await screen.read()
    screen.say({ bad: true, text: { ...REFUSED, ...screen.refused }[known?.code ?? ""] ?? `Refusé : ${describe(error)}` })
  }
}
