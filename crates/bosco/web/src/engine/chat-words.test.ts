import { expect, it } from "vitest"
import { toolLine } from "../../../../../webui/src/session/toolText"
import { CHAT_WORDS_FR } from "./chat-words"

it("asks in French about a call that repeats or that no rule covers", () => {
  const { reason } = CHAT_WORDS_FR.permission
  expect(reason("fetch was called 3 times in a row with the same arguments")).toBe(
    "« fetch » est appelé pour la 3e fois de suite avec les mêmes paramètres : la réponse tourne peut-être en rond. « Une fois » laisse passer cet appel. « Refuser » l’arrête, avec ceux prévus juste après lui.")
  expect(reason("no permission rule covers this call")).toBe("Aucune règle ne dit si cet appel est permis : à vous de décider.")
  expect(reason("`write` acts in /srv")).toBe("`write` acts in /srv")
})

it("keeps Bosco's tool lines silent about who allowed a call", () => {
  const call = { id: "c", name: "bash", args: { command: "ls" }, status: "ok" as const, metadata: { permission_gate: { policy_version: 3, source: "captain" } } }
  expect(toolLine(call, CHAT_WORDS_FR.tools).meta).toBe("")
})

it("leaves code blocks plain and says nothing of a turn's duration", () => {
  expect(CHAT_WORDS_FR.code).toBeNull()
  expect(CHAT_WORDS_FR.transcript.duration).toBeNull()
})
