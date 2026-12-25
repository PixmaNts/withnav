import { afterEach, describe, expect, it, vi } from "vitest"
import { assistantSessionClient } from "./conversation-client"
import { changeLines, type PersonaDraft } from "./persona-drafts"

const draft = (only_model: boolean) => ({ kind: "edit", changes: { only_model } }) as unknown as PersonaDraft
const words = "Ce persona n’utilise que a/one. Avec b/two, cet autre modèle lira la conversation."
const answer = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } })
const refused = () => answer(409, { code: "other_reader", status: 409, title: "Conflict", errors: [{ code: "other_reader", path: "/model", message: words }] })

afterEach(() => vi.unstubAllGlobals())

describe("« N’utiliser que ce modèle »", () => {
  it("is never switched off by a draft without being written", () => {
    expect(changeLines(draft(false))).toEqual([{ label: "N’utiliser que ce modèle", value: "désactivé : d’autres modèles liront ce qu’il lit" }])
    expect(changeLines(draft(true))).toEqual([{ label: "N’utiliser que ce modèle", value: "activé" }])
  })

  it("sends another model only once he confirmed it", async () => {
    for (const yes of [false, true]) {
      const sent: string[] = []
      vi.stubGlobal("fetch", vi.fn(async (_url: string, init: RequestInit) => {
        sent.push(String(init.body))
        return sent.length === 1 ? refused() : answer(200, { ok: true })
      }))
      const confirm = vi.fn(async (_words: string) => yes)
      const client = assistantSessionClient("budget", () => {}, undefined, undefined, undefined, confirm)
      const chosen = client.selectModel("s1", "b/two")
      if (yes) await chosen
      else await expect(chosen).rejects.toThrow("Le modèle n’a pas été changé.")
      expect(confirm).toHaveBeenCalledWith(words)
      expect(sent.map((body) => JSON.parse(body))).toEqual(yes ? [{ model: "b/two" }, { model: "b/two", other_reader_confirmed: true }] : [{ model: "b/two" }])
    }
  })
})

it("names the outside agents a draft removes", () => {
  const lines = changeLines({ kind: "edit", changes: { add_agents: ["other"], remove_agents: ["helper"] } } as unknown as PersonaDraft)
  expect(lines).toEqual([{ label: "Agents extérieurs ajoutés", value: "other" }, { label: "Agents extérieurs retirés", value: "helper" }])
})
