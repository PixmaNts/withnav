import { useSyncExternalStore } from "react"
import type { UpdateView } from "./admin-api"

/** The one sentence for a change that waits for a restart. */
export const RESTART = "Redémarrez l’assistant pour appliquer ce changement."

type Channel = UpdateView["channel"]
let channel: Channel | null = null
const listeners = new Set<() => void>()
const subscribe = (cb: () => void) => { listeners.add(cb); return () => { listeners.delete(cb) } }

/** Takes what the update read says about how the host runs: it is the one place that knows. */
export function setHostChannel(next: Channel) {
  channel = next
  for (const cb of listeners) cb()
}

/**
 * How to restart. An enabled update channel, or one asking for the service to be reinstalled, means the assistant runs
 * under its systemd user service; `not_under_service` means it was started by hand; anything else says neither.
 */
function how(host: Channel | null) {
  if (host?.state === "enabled" || host?.reason === "service_outdated") return "Sur la machine de l’assistant, lancez : systemctl --user restart withnav-assistant."
  if (host?.reason === "not_under_service") return "Vous l’avez lancé à la main : arrêtez-le, puis relancez-le."
  return "Sur la machine de l’assistant, relancez son service à la main."
}

export const useRestartHow = () => how(useSyncExternalStore(subscribe, () => channel, () => null))

/** The sentence and how to do it. */
export function RestartNote() {
  return <>{RESTART} {useRestartHow()}</>
}
