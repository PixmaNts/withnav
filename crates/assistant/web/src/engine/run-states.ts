/** A run's states in words. One that has not ended can still be cancelled, and is read again while it matters. */
const UNFINISHED: Record<string, string> = { held: "Retenue", queued: "En file", running: "En cours", waiting: "En attente" }

export const RUN_STATE: Record<string, string> = {
  ...UNFINISHED, succeeded: "Réussie", failed: "Échouée", timed_out: "Délai dépassé", stopped: "Arrêtée", cancelled: "Annulée",
}

export const unfinished = (state: string) => Object.hasOwn(UNFINISHED, state)
