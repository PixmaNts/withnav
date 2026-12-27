import { useEffect, useState } from "react"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { typo } from "../display/values"
import { HttpError } from "@withnav/chat"
import { answerSecret, secretNames } from "./conversation-client"
import { SecretField } from "./secret-field"

/** A secret a turn asked for, and where its request stands. */
export type SecretAsked = { call: string; name: string; label: string; reason: string; state: "waiting" | "stored" | "declined" | "ignored" }

const REFUSED_FR: Record<string, string> = {
  secret_not_saved: "Le secret n’a pas été enregistré : vérifiez que le coffre est ouvert (Administration › Secrets).",
  secret_stale: "Cette demande n’attend plus : rien n’a été enregistré.",
}

/** A persona's request for a secret, in place in its conversation: the value goes to the vault, never to the model. */
export function SecretRequest({ persona, conversation, asked }: { persona: string; conversation: string; asked: SecretAsked }) {
  // Bosco keeps the asked name in lower case.
  const name = asked.name.toLowerCase()
  const waiting = asked.state === "waiting"
  const [replaces, setReplaces] = useState(false)
  const [notice, setNotice] = useState<string | null>(null)
  useEffect(() => { if (waiting) secretNames().then((names) => setReplaces(names.includes(name)), () => {}) }, [waiting, name])
  const answer = async (value: string | null) => {
    setNotice(null)
    try {
      await answerSecret(persona, conversation, asked.call, value)
      return true
    } catch (e) {
      setNotice(e instanceof HttpError ? REFUSED_FR[e.reason ?? ""] ?? e.message : String(e))
      return false
    }
  }
  return (
    <article aria-label={`Secret demandé : ${asked.label}`} className="flex min-w-0 flex-col gap-3 rounded-xl border bg-card p-4 text-card-foreground">
      <div className="flex flex-wrap items-center gap-2">
        <Badge variant="outline">Secret demandé</Badge>
        <span className="font-semibold [overflow-wrap:anywhere]">{typo(asked.label)}</span>
      </div>
      <p className="m-0 [overflow-wrap:anywhere]">{typo(`Pour : ${asked.reason}`)}</p>
      {waiting ? <>
        <SecretField id={`secret-${asked.call}`} label={`Valeur du secret « ${name} »`} send={answer} />
        {replaces && <p className="m-0 text-meta text-warn">{typo(`Un secret « ${name} » existe déjà : la valeur sera remplacée.`)}</p>}
        <div><Button variant="outline" className="pointer-coarse:min-h-11" onClick={() => void answer(null)}>Ignorer</Button></div>
      </> : <p role="status" className="m-0 text-muted-foreground">{typo(asked.state === "stored" ? `Enregistré sous « ${name} ».` : "Sans réponse : rien n’a été enregistré.")}</p>}
      {notice && <p role="status" className="m-0 text-meta text-destructive [overflow-wrap:anywhere]">{typo(notice)}</p>}
    </article>
  )
}
