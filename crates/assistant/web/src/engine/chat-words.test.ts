import { expect, it } from "vitest"
import { CHAT_WORDS_FR } from "./chat-words"

it("says in French why a repeated call asks, and what each answer does", () => {
  const { reason } = CHAT_WORDS_FR.permission
  expect(reason("extension_try gave the same result 2 times in a row for the same arguments")).toBe(
    "« extension_try » a donné 2 fois de suite le même résultat : la réponse tourne peut-être en rond. « Une fois » laisse continuer, sans reposer la question aux prochains appels identiques. « Refuser » arrête cet appel, et la réponse cherche autrement.")
  expect(reason("fetch was called 20 times in a row with the same arguments")).toContain("20 fois de suite à l’identique, avec des résultats différents")
  expect(reason("`write` acts in /srv")).toBe("`write` acts in /srv")
})
