import { useEffect, useState } from "react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { typo } from "../display/values"
import { testMcp, type McpTool } from "./admin/mcp-api"
import { MAYBE_DONE, reasonOf, storeProposalSecret, EngineError, type ProposalView } from "./api"
import { nameOf, usePersonaIds } from "./persona-names"
import { SecretField } from "./secret-field"

/** Why a server cannot be reached, by the server's code. */
const PROBLEMS: Record<string, string> = {
  token_refused: "Jeton refusé par le serveur (401 ou 403). Vérifiez-le, ou créez-en un autre chez ce service.",
  oauth: "Ce serveur demande une connexion OAuth, que Bosco ne sait pas faire. S’il donne aussi des jetons d’accès, vérifiez celui que vous avez saisi.",
  unreachable: "Pas de réponse à cette adresse.",
  not_mcp: "Cette adresse ne répond pas comme un serveur MCP.",
  certificate: "Certificat refusé : la machine de Bosco ne reconnaît pas celui de ce serveur.",
  redirected: "Le serveur renvoie vers une autre adresse : rien n’y a été envoyé. Demandez une proposition avec la bonne adresse.",
  secret_missing: "Un secret nommé dans un en-tête n’est pas enregistré : ajoutez-le dans Administration › Secrets.",
  vault_locked: "Le coffre des secrets est verrouillé : ouvrez Administration › Secrets.",
}

export type McpPicked = { persona: string; tools: string[] }
type Asked = McpPicked & { url: string; headers: Record<string, string>; token_header: string | null }

/**
 * What the owner does of a proposed MCP server before he accepts it: type its token, try it, then choose who gets which
 * tools. `pick` gets that choice once a try listed the tools, and null before.
 */
export function McpConnect({ view, reread, pick }: { view: ProposalView; reread: () => Promise<void>; pick: (picked: McpPicked | null) => void }) {
  const asked = view.edit as Asked
  const personas = usePersonaIds()
  const [offered, setOffered] = useState<McpTool[] | null>(null)
  const [persona, setPersona] = useState(asked.persona)
  const [ticked, setTicked] = useState<string[]>([])
  const [notice, setNotice] = useState<{ text: string; bad: boolean } | null>(null)
  const [busy, setBusy] = useState(false)
  useEffect(() => { pick(offered ? { persona, tools: ticked } : null) }, [offered, persona, ticked, pick])
  const stored = asked.token_header !== null && asked.token_header in asked.headers
  const said = (code: string) => setNotice({ bad: true, text: PROBLEMS[code] ?? `Refusé : ${code}` })

  const keep = async (value: string) => {
    setNotice(null)
    setOffered(null)
    try {
      await storeProposalSecret(view.id, value)
    } catch (e) {
      if (e instanceof EngineError && e.unknown) {
        setNotice({ bad: true, text: MAYBE_DONE })
        await reread()
      } else said((e instanceof EngineError && e.fields[0]?.message) || reasonOf(e))
      return false
    }
    await reread()
    return true
  }
  const test = async () => {
    setBusy(true)
    setNotice(null)
    setOffered(null)
    try {
      const result = await testMcp({ url: asked.url, headers: asked.headers })
      if (result.ok) {
        setOffered(result.tools)
        setTicked(asked.tools.filter((tool) => result.tools.some((t) => t.name === tool)))
        setNotice({ bad: false, text: result.tools.length > 0 ? "Connexion réussie." : "Connexion réussie, mais le serveur ne propose aucun outil." })
      } else said(result.problem)
    } catch (e) {
      if (e instanceof EngineError && e.unknown) setNotice({ bad: true, text: "Pas de réponse de Bosco : réessayez." })
      else said(reasonOf(e))
    }
    setBusy(false)
  }

  return (
    <div className="flex min-w-0 flex-col gap-3">
      {asked.token_header !== null && <SecretField id={`token-${view.id}`} send={keep}
        label={stored ? `Remplacer le jeton enregistré (en-tête ${asked.token_header})` : `Jeton (en-tête ${asked.token_header})`} />}
      <div><Button variant="outline" className="pointer-coarse:min-h-11" disabled={busy || (asked.token_header !== null && !stored)} onClick={() => void test()}>{busy ? "Essai en cours…" : "Tester"}</Button></div>
      {notice && <p role="status" className={notice.bad ? "m-0 text-destructive" : "m-0 text-accent-text"}>{typo(notice.text)}</p>}
      {offered && offered.length > 0 && <>
        <Field>
          <FieldLabel htmlFor={`persona-${view.id}`}>Qui reçoit ces outils</FieldLabel>
          <select id={`persona-${view.id}`} className="h-9 rounded-md border bg-card px-2" value={persona} onChange={(event) => setPersona(event.target.value)}>
            {[...new Set([asked.persona, ...personas])].map((id) => <option key={id} value={id}>{nameOf(id)}</option>)}
          </select>
        </Field>
        <fieldset className="m-0 flex min-w-0 flex-col gap-1.5 border-0 p-0">
          <legend className="mb-1 p-0 font-medium">Outils à accorder</legend>
          {offered.length > 3 && <div><Button size="sm" variant="outline" onClick={() => setTicked(offered.map((t) => t.name))}>Tout cocher</Button></div>}
          {offered.map((tool) => (
            <label key={tool.name} className="flex items-start gap-2 pointer-coarse:min-h-11 [overflow-wrap:anywhere]">
              <input type="checkbox" className="mt-1" checked={ticked.includes(tool.name)}
                onChange={() => setTicked((now) => (now.includes(tool.name) ? now.filter((t) => t !== tool.name) : [...now, tool.name]))} />
              <span className="min-w-0">
                {tool.name} <span className="text-meta text-muted-foreground">· {tool.read_only ? "lit seulement, d’après le serveur" : "peut agir"}</span>
                {tool.description && <span className="block text-meta text-muted-foreground">{typo(`Le serveur dit : « ${tool.description} »`)}</span>}
              </span>
            </label>
          ))}
        </fieldset>
      </>}
    </div>
  )
}
