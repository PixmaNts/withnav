import { useCallback, useEffect, useRef, useState } from "react"
import { CheckIcon, PlugsIcon, XIcon } from "@phosphor-icons/react"
import type { SessionView } from "@withnav/chat"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Sheet, SheetClose, SheetContent, SheetHeader, SheetTitle } from "@/components/ui/sheet"
import { typo } from "../display/values"
import { TokenTarget } from "./admin/address"
import { installMcp, McpError, mcpRequest, testMcp, type McpHolder, type McpSheetServer, type McpTool } from "./admin/mcp-api"
import { outcomeOf, record, useDraftOutcomes, type DraftOutcome } from "./persona-drafts"
import { nameOf } from "./persona-names"

/**
 * The MCP server the Coordinator prepared in a conversation with its `mcp_draft` tool
 * (crates/assistant/src/mcp_sheet.rs): only a successful call's result is read. A draft writes nothing. The token is
 * typed here, kept in this sheet's memory only, and sent to the test and the save alone.
 */
export type McpDraft = {
  call: string
  id: string
  url: string
  /** The origin the host read in `url`, in ASCII: where a token really goes. */
  origin: string
  tokenHeader: string | null
  headers: Record<string, string>
  tools: string[]
  persona: string
  baseRevision: string
}

const isObject = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)
const strings = (v: unknown) => (Array.isArray(v) ? v.filter((s): s is string => typeof s === "string") : [])

/** The drafts of a conversation's successful `mcp_draft` calls, oldest first. */
export function mcpDraftsIn(view: SessionView): McpDraft[] {
  const out: McpDraft[] = []
  for (const call of Object.values(view.tools)) {
    if (call.name !== "mcp_draft" || call.status !== "ok" || !call.output) continue
    let parsed: unknown
    try { parsed = JSON.parse(call.output) } catch { continue }
    if (!isObject(parsed) || parsed.saved !== false || !isObject(parsed.draft)) continue
    const d = parsed.draft
    if (typeof d.id !== "string" || typeof d.url !== "string" || typeof d.origin !== "string" || typeof d.persona !== "string" || typeof d.base_revision !== "string" || !isObject(d.headers)) continue
    out.push({
      call: call.id, id: d.id, url: d.url, origin: d.origin, persona: d.persona, baseRevision: d.base_revision, tools: strings(d.tools),
      tokenHeader: typeof d.token_header === "string" ? d.token_header : null,
      headers: Object.fromEntries(Object.entries(d.headers).map(([name, value]) => [name, String(value)])),
    })
  }
  return out
}

const PROBLEMS: Record<string, string> = {
  token_refused: "Jeton refusé par le serveur (401 ou 403). Vérifiez-le, ou créez-en un autre chez ce service.",
  oauth: "Ce serveur demande une connexion OAuth, que Bosco ne sait pas faire. S’il donne aussi des jetons d’accès, vérifiez celui que vous avez saisi.",
  unreachable: "Pas de réponse à cette adresse.",
  not_mcp: "Cette adresse ne répond pas comme un serveur MCP.",
  certificate: "Certificat refusé : la machine de Bosco ne reconnaît pas celui de ce serveur.",
  redirected: "Le serveur renvoie vers une autre adresse : rien n’y a été envoyé. Demandez une proposition avec la bonne adresse.",
}
const REFUSALS: Record<string, string> = {
  ...PROBLEMS,
  mcp_exists: "Un serveur de ce nom a été déclaré entre-temps. Cochez « Remplacer » pour l’écraser.",
  mcp_invalid: "La déclaration n’est pas acceptée (jeton sur une seule ligne, sans accent ; outils proposés par le serveur).",
  mcp_rolled_back: "L’enregistrement n’a pas pu être terminé : tout a été annulé.",
  mcp_linked: "persona-mcp.json est un lien symbolique : modifiez le fichier qu’il désigne.",
  mcp_unreadable: "Le fichier persona-mcp.json ne peut pas être lu : ouvrez Administration › Serveurs MCP.",
  persona_refused: "Les droits de ce persona n’ont pas pu être enregistrés.",
  secret_missing: "Un secret nommé dans un en-tête n’est pas enregistré : ajoutez-le dans Administration › Secrets.",
  vault_locked: "Le coffre des secrets est verrouillé : ouvrez Administration › Secrets.",
}
const STALE = "Les serveurs MCP ont changé depuis cette proposition."
const DONE: Partial<Record<DraftOutcome, string>> = {
  saved: "Déjà enregistré depuis cette page.",
  dismissed: "Écarté : rien n’a été changé.",
  unknown: "Envoyé sans réponse lisible : il n’est pas renvoyé. Vérifiez dans Administration › Serveurs MCP.",
}
const STATE: Partial<Record<DraftOutcome, string>> = { saved: "Enregistré", dismissed: "Écarté", unknown: "Résultat inconnu" }

/** One proposed server: its address, the token's field, « Tester », the tools, then « Enregistrer ». */
export function McpDraftSheet({ draft, conversation, personas, onClose, onUnauthorized }: {
  draft: McpDraft
  conversation: string
  personas: string[]
  onClose: () => void
  onUnauthorized: () => void
}) {
  const outcome = outcomeOf(useDraftOutcomes(), conversation, draft.call)
  // The declarations as last read, and the revision this sheet saves on.
  const [present, setPresent] = useState<{ revision: string; exists: boolean } | { error: true } | null>(null)
  const [base, setBase] = useState(draft.baseRevision)
  const [token, setToken] = useState("")
  const [offered, setOffered] = useState<McpTool[] | null>(null)
  const [holders, setHolders] = useState<McpHolder[]>([])
  const [workflows, setWorkflows] = useState<string[]>([])
  // Counts what was typed or reread: an answer about an earlier value is dropped.
  const asked = useRef(0)
  const [ticked, setTicked] = useState<string[]>([])
  const [persona, setPersona] = useState(draft.persona)
  const [replace, setReplace] = useState(false)
  const [needsToken, setNeedsToken] = useState(false)
  const [notice, setNotice] = useState<{ text: string; bad: boolean } | null>(null)
  const [busy, setBusy] = useState<"test" | "save" | null>(null)

  const read = useCallback(async () => {
    try {
      const state = await mcpRequest()
      setPresent({ revision: state.revision, exists: state.servers.some((s) => s.id === draft.id) })
      return state.revision
    } catch (e) {
      if (e instanceof McpError && e.status === 401) onUnauthorized()
      else setPresent({ error: true })
      return null
    }
  }, [draft.id, onUnauthorized])
  useEffect(() => { void read() }, [read])

  // The stored secrets the proposal would send there.
  const secrets = Object.values(draft.headers).flatMap((value) => /\{secret:([a-z0-9_]+)\}/.exec(value)?.[1] ?? [])
  const header = draft.tokenHeader ?? (needsToken ? "Authorization" : null)
  const server = (): McpSheetServer => ({
    id: draft.id, url: draft.url, headers: draft.headers,
    ...(header && token.trim() ? { token_header: header, token } : {}),
  })
  const known = present !== null && !("error" in present)
  const stale = known && present.revision !== base
  const exists = known && present.exists
  const missingToken = draft.tokenHeader !== null && !token.trim()

  const failed = (e: unknown) => {
    if (e instanceof McpError && e.status === 401) return onUnauthorized()
    if (e instanceof McpError && e.code === "mcp_changed") return void read()
    const words = e instanceof McpError ? REFUSALS[e.code] ?? "Refusé." : "Pas de réponse de Bosco."
    setNotice({ bad: true, text: words })
  }

  const test = async () => {
    setBusy("test")
    setNotice(null)
    setOffered(null)
    const asking = ++asked.current
    try {
      const result = await testMcp(server())
      if (asking !== asked.current) return
      if (result.ok) {
        setOffered(result.tools)
        setTicked(draft.tools.filter((tool) => result.tools.some((t) => t.name === tool)))
        setHolders(result.holders ?? [])
        setWorkflows(result.workflows ?? [])
        setNotice({ bad: false, text: result.tools.length > 0 ? "Connexion réussie." : "Connexion réussie, mais le serveur ne propose aucun outil." })
      } else {
        if (result.problem === "token_refused" || result.problem === "oauth") setNeedsToken(true)
        setNotice({ bad: true, text: PROBLEMS[result.problem] ?? "La connexion a échoué." })
      }
    } catch (e) { if (asking === asked.current) failed(e) } finally { setBusy(null) }
  }

  const save = async () => {
    setBusy("save")
    setNotice(null)
    try {
      const done = await installMcp({ ...server(), revision: base, persona, tools: ticked, replace })
      setToken("")
      record(conversation, draft.call, "saved")
      const kept = done.secret ? ` Jeton rangé dans le secret « ${done.secret} ».` : ""
      const refused = done.not_in_service ?? []
      setNotice(refused.length > 0
        ? { bad: true, text: `Enregistré, mais non mis en service : ${refused.map((r) => r.why).join(" ; ")}.${kept}` }
        : { bad: false, text: `Enregistré.${kept} Les outils cochés sont disponibles dès le prochain message.${holders.length > 0 ? " Les droits sur l’ancien serveur ont été retirés, sauf les outils cochés." : ""}` })
    } catch (e) {
      if (e instanceof McpError && e.code === "mcp_rights_withdrawn") {
        setNotice({ bad: true, text: `L’enregistrement n’a pas pu être terminé : le serveur, le jeton et les droits des personas sont comme avant, mais ces workflows ont perdu leur droit sur les outils de ce serveur : ${e.details[0]?.message ?? ""}. Pour le leur rendre, approuvez une nouvelle version de chacun, ou recommencez ici.` })
      } else if (e instanceof McpError && (e.status < 500 || e.code === "mcp_rolled_back")) {
        if (e.code === "mcp_exists" || e.code === "mcp_changed") void read()
        if (e.code !== "mcp_changed") setNotice({ bad: true, text: `Rien n’a été enregistré. ${REFUSALS[e.code] ?? "Refusé."}` })
        if (e.status === 401) onUnauthorized()
      } else {
        // It may have happened: never sent again from here.
        setToken("")
        record(conversation, draft.call, "unknown")
        setNotice({ bad: true, text: DONE.unknown! })
      }
    } finally { setBusy(null) }
  }

  const again = async () => {
    const revision = await read()
    if (!revision) return
    setBase(revision)
    asked.current++
    setOffered(null)
    setNotice(null)
  }

  return (
    <Sheet open onOpenChange={(open) => { if (!open) onClose() }}>
      <SheetContent side="right" showCloseButton={false} data-section="mcp-draft-sheet" className="w-[min(32rem,100vw)] gap-0 overflow-auto bg-background p-0 sm:max-w-[32rem]">
        <SheetHeader className="flex-row items-center justify-between border-b py-1 pr-1.5 pl-4">
          <SheetTitle className="font-semibold">{typo(`Serveur MCP proposé : ${draft.id}`)}</SheetTitle>
          <SheetClose render={<Button variant="ghost" size="icon" aria-label="Fermer" />}><XIcon aria-hidden /></SheetClose>
        </SheetHeader>
        <article data-mcp-draft-call={draft.call} className="flex flex-col gap-3 p-4">
          <p className="m-0 text-meta text-muted-foreground">{typo("Préparé par le Coordinateur. Rien n’est enregistré tant que vous n’appuyez pas vous-même sur « Enregistrer ».")}</p>
          <dl className="m-0 flex flex-col gap-1.5 rounded-xl border bg-card p-3.5 [overflow-wrap:anywhere]">
            <div><dt className="font-medium">Nom</dt><dd className="m-0">{draft.id}</dd></div>
            <div><dt className="font-medium">Adresse</dt><dd className="m-0">{draft.url}</dd></div>
            {Object.entries(draft.headers).map(([name, value]) => (
              <div key={name}><dt className="font-medium">{name}</dt><dd className="m-0">{value}</dd></div>
            ))}
          </dl>
          {!outcome && <>
            {(header || secrets.length > 0) && <TokenTarget url={draft.url} origin={draft.origin} token={header !== null} secrets={secrets} />}
            {header && <Field>
              <FieldLabel htmlFor="mcp-draft-token">Jeton (en-tête {header})</FieldLabel>
              <Input id="mcp-draft-token" type="password" autoComplete="off" value={token}
                onChange={(event: { target: { value: string } }) => { asked.current++; setToken(event.target.value); setOffered(null); setNotice(null) }} />
              <p className="m-0 text-meta text-muted-foreground">{typo("Il va directement dans le coffre des secrets. Il n’entre ni dans la conversation ni chez le modèle.")}</p>
            </Field>}
            {present && "error" in present && <p role="alert" className="m-0 text-meta text-destructive">{typo("Les serveurs MCP sont illisibles : ouvrez Administration › Serveurs MCP.")}</p>}
            {stale && <div role="alert" className="flex flex-wrap items-center gap-2 text-meta text-warn">
              <span>{typo(STALE)}</span>
              <Button size="sm" variant="outline" onClick={() => void again()}>Préparer à nouveau</Button>
            </div>}
            <div><Button variant="outline" className="pointer-coarse:min-h-11" disabled={busy !== null || missingToken} onClick={() => void test()}>{busy === "test" ? "Test en cours…" : "Tester"}</Button></div>
          </>}
          {notice && <p role="status" className={notice.bad ? "m-0 text-destructive" : "m-0 text-accent-text"}>{typo(notice.text)}</p>}
          {!notice && outcome && <p role="status" className="m-0 text-muted-foreground">{typo(DONE[outcome] ?? "")}</p>}
          {!outcome && offered && offered.length > 0 && <>
            <Field>
              <FieldLabel htmlFor="mcp-draft-persona">Qui reçoit ces outils</FieldLabel>
              <select id="mcp-draft-persona" className="h-9 rounded-md border bg-card px-2" value={persona} onChange={(event) => setPersona(event.target.value)}>
                {[...new Set([draft.persona, ...personas])].map((id) => <option key={id} value={id}>{nameOf(id)}</option>)}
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
          {!outcome && offered && holders.length > 0 && <div className="flex flex-col gap-1 text-meta text-warn">
            <p className="m-0">{typo("Des droits existent déjà sur un serveur de ce nom. En enregistrant, ils sont retirés, sauf les outils cochés :")}</p>
            <ul className="m-0 pl-4">
              {[...new Set([...holders.map((h) => h.persona), ...(ticked.length > 0 ? [persona] : [])])].map((id) => (
                <li key={id}>{typo(`${nameOf(id)} : ${id === persona && ticked.length > 0 ? `gardera ${ticked.join(", ")}` : "ne gardera aucun outil"}`)}</li>
              ))}
            </ul>
          </div>}
          {!outcome && offered && workflows.length > 0 && <p className="m-0 text-meta text-warn [overflow-wrap:anywhere]">
            {typo(`En enregistrant, les workflows approuvés sur ce serveur (${workflows.join(", ")}) n’appelleront plus ses outils : leurs exécutions seront refusées à cette étape jusqu’à ce que vous approuviez une nouvelle version.`)}
          </p>}
          {!outcome && exists && <label className="flex items-start gap-2 text-warn pointer-coarse:min-h-11">
            <input type="checkbox" className="mt-1" checked={replace} onChange={() => setReplace(!replace)} />
            {typo(`Remplacer le serveur « ${draft.id} » déjà déclaré`)}
          </label>}
          {!outcome && <div className="flex flex-wrap gap-2">
            {!stale && <Button className="pointer-coarse:min-h-11" disabled={busy !== null || !known || offered === null || (exists && !replace)} onClick={() => void save()}><CheckIcon aria-hidden />{busy === "save" ? "Enregistrement…" : "Enregistrer"}</Button>}
            <Button variant="outline" className="pointer-coarse:min-h-11" disabled={busy !== null} onClick={() => { record(conversation, draft.call, "dismissed"); onClose() }}>Écarter</Button>
          </div>}
        </article>
      </SheetContent>
    </Sheet>
  )
}

/** A draft in the conversation's context, opening its sheet; done ones say what became of them. */
export function McpDraftItem({ draft, outcome, onOpen }: { draft: McpDraft; outcome: DraftOutcome | undefined; onOpen: () => void }) {
  return (
    <button type="button" data-mcp-draft-call={draft.call} onClick={onOpen}
      className="flex w-full items-start gap-2 rounded-lg border bg-card p-2.5 text-left text-foreground hover:border-foreground/30">
      <PlugsIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-warn" />
      <div className="min-w-0">
        <div className="font-medium [overflow-wrap:anywhere]">{typo(`Serveur MCP proposé : ${draft.id}`)}</div>
        <div className="text-muted-foreground">{typo((outcome && STATE[outcome]) ?? "À relire")}</div>
      </div>
    </button>
  )
}
