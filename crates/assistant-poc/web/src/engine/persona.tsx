import { cn } from "cn"
import { Avatar, AvatarFallback } from "@/components/ui/avatar"

/** The persona the Conversation tab opens when the hash names none. */
export const DEFAULT_PERSONA = "coordinator"

/** How the page names each persona the host serves today; an unknown one by its id. */
const NAMES: Record<string, string> = { coordinator: "Coordinateur", budget: "Budget", ops: "Ops", shopper: "Shopper" }
export const nameOf = (persona: string) => NAMES[persona] ?? (persona.charAt(0).toUpperCase() + persona.slice(1))

// Each persona keeps the WithNav crew colour it has in the design reference, so the same face marks it in the
// conversation list, the thread and Personas. A persona added later gets a neutral one rather than a borrowed face.
const COLORS: Record<string, string> = { coordinator: "var(--nav)", budget: "var(--lux)", ops: "var(--vig)", shopper: "var(--car)" }
export const colorOf = (persona: string) => COLORS[persona] ?? "var(--son)"

/** The persona's face: its initial on its colour, a rounded square as in the design reference. */
export function PersonaAvatar({ persona, size = "default", className }: { persona: string; size?: "sm" | "default"; className?: string }) {
  return (
    <Avatar aria-hidden size={size} className={cn("rounded-md after:rounded-md", size === "sm" ? "size-6" : "size-8", className)}>
      <AvatarFallback className="rounded-md font-semibold text-background" style={{ background: colorOf(persona) }}>
        {nameOf(persona).charAt(0).toUpperCase()}
      </AvatarFallback>
    </Avatar>
  )
}

/** `#conversation/<persona>[/<id>]`; `replace` swaps the history entry, as a create's answer does. */
export function openConversation(persona: string, id: string | null, replace = false) {
  const hash = `#conversation/${encodeURIComponent(persona)}${id ? `/${encodeURIComponent(id)}` : ""}`
  if (!replace) { location.hash = hash; return }
  history.replaceState(history.state, "", hash)
  window.dispatchEvent(new HashChangeEvent("hashchange"))
}
