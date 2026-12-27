import { useEffect, useState } from "react"
import { Button } from "@/components/ui/button"

/** The one sentence for a change that waits for a restart. */
export const RESTART = "Redémarrez Bosco pour appliquer ce changement."

type Turn = { persona: string; name: string | null; state: "working" | "waiting_for_you" }
type State = { instance: string; available: boolean; why?: string; detail?: string; waiting: boolean; turns: Turn[] }

async function call(method: "GET" | "POST" | "DELETE", body?: object): Promise<State> {
  const response = await fetch("/api/v1/admin/restart", {
    method, credentials: "same-origin",
    headers: { accept: "application/json", "x-assistant-request": "1", ...(body ? { "content-type": "application/json" } : {}) },
    body: body ? JSON.stringify(body) : undefined,
  })
  if (!response.ok) throw new Error(String(response.status))
  return (await response.json()) as State
}

function unavailable(state: State): string {
  switch (state.why) {
    case "platform":
      return "Sur ce système, Bosco ne peut pas se relancer lui-même. Arrêtez-le, puis relancez-le."
    case "program_missing":
      return "Le programme de Bosco n’est plus à sa place : réinstallez-le avant de le relancer."
    case "next_start":
      return `Bosco ne redémarrerait pas avec ces réglages : ${state.detail ?? "raison inconnue"}. Corrigez-les d’abord.`
    default:
      return "Ce Bosco ne peut pas se relancer lui-même. Arrêtez-le, puis relancez-le."
  }
}

const turnLine = (t: Turn) => `${t.name ?? t.persona} ${t.state === "working" ? "travaille." : "attend votre réponse ; sa demande vous attendra encore."}`

type Step = { at: "idle" } | { at: "asking"; state: State } | { at: "going"; from: string; waiting: boolean } | { at: "refused"; text: string }

/**
 * « Redémarrer Bosco »: it says which turns are under way and offers to wait or to restart anyway, then reads the host
 * until another process answers and reloads the page.
 */
export function RestartButton({ reload = () => window.location.reload() }: { reload?: () => void }) {
  const [step, setStep] = useState<Step>({ at: "idle" })
  const failed = () => setStep({ at: "refused", text: "Bosco n’a pas répondu. Vérifiez qu’il tourne, puis recommencez." })

  const go = (state: State, when: "now" | "idle") =>
    call("POST", { when }).then(
      (answer) => (answer.available ? setStep({ at: "going", from: state.instance, waiting: when === "idle" }) : setStep({ at: "refused", text: unavailable(answer) })),
      failed,
    )

  const ask = () =>
    call("GET").then((state) => {
      if (!state.available) setStep({ at: "refused", text: unavailable(state) })
      else if (state.turns.length > 0) setStep({ at: "asking", state })
      else void go(state, "now")
    }, failed)

  const from = step.at === "going" ? step.from : null
  useEffect(() => {
    if (from === null) return
    // A read that fails is Bosco between its two processes.
    const timer = window.setInterval(() => { void call("GET").then((s) => { if (s.instance !== from) reload() }, () => {}) }, 1000)
    return () => window.clearInterval(timer)
  }, [from])

  if (step.at === "asking") {
    return (
      <span className="flex flex-col items-start gap-2">
        {step.state.turns.map((t) => <span key={`${t.persona}:${t.state}`}>{turnLine(t)}</span>)}
        <span className="flex flex-wrap gap-2">
          <Button size="sm" onClick={() => void go(step.state, "idle")}>Attendre la fin</Button>
          <Button size="sm" variant="outline" onClick={() => void go(step.state, "now")}>Redémarrer quand même</Button>
          <Button size="sm" variant="ghost" onClick={() => setStep({ at: "idle" })}>Annuler</Button>
        </span>
      </span>
    )
  }
  if (step.at === "going") {
    return (
      <span className="flex flex-col items-start gap-2" role="status">
        <span>{step.waiting ? "Bosco redémarrera à la fin du travail en cours, puis cette page se rechargera." : "Bosco redémarre, puis cette page se rechargera."}</span>
        {step.waiting && <Button size="sm" variant="outline" onClick={() => void call("DELETE").then(() => setStep({ at: "idle" }), failed)}>Ne plus redémarrer</Button>}
      </span>
    )
  }
  return (
    <span className="flex flex-col items-start gap-2">
      {step.at === "refused" && <span role="alert">{step.text}</span>}
      <Button size="sm" variant="outline" onClick={() => void ask()}>Redémarrer Bosco</Button>
    </span>
  )
}

/** The sentence and the button that does it. */
export function RestartNote({ reload }: { reload?: () => void }) {
  return <span className="flex flex-col items-start gap-2"><span>{RESTART}</span><RestartButton reload={reload} /></span>
}
