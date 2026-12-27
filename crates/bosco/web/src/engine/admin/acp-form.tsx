import { useEffect, useRef, useState, type ReactNode } from "react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Textarea } from "@/components/ui/textarea"
import { typo } from "../../display/values"
import { AcpError, tryAcp, type AcpDeclared, type AcpFailed, type AcpTested, type AcpTried } from "./acp-api"
import { visible } from "./mcp"

/** What is true of any outside agent, said wherever one is declared. */
export const LIMITS = "Un agent extérieur suit ses propres règles, appelle son propre modèle avec son propre compte, sur la machine où il tourne, et Bosco ne l’enferme pas. En bypass, il agit sans demander. Le Coordinateur ne lui confie un travail que si vous cochez cet agent dans sa fiche (Personas)."

export const REASONS: Record<string, string> = {
  id: "L’identifiant contient 1 à 24 lettres minuscules, chiffres, « - » ou « _ ».",
  name: "Le nom est vide ou trop long.",
  mode: "L’agent n’a pas annoncé ce mode.",
  command: "La commande est vide ou trop longue.",
  program: "Le programme est un chemin absolu, ou un nom trouvé dans le PATH de Bosco.",
  reference_in_command: "Une référence {secret:…} ou {env:…} n’est pas remplacée dans la commande : passez-la par une variable.",
  token: "La commande contient ce qui ressemble à un jeton. Enregistrez-le dans Administration › Secrets et passez-le par une variable.",
  folder: "Le dossier est un chemin absolu.",
  folder_missing: "Ce dossier n’existe pas sur la machine qui héberge Bosco.",
  env_name: "Un nom de variable est invalide.",
  loader_name: "Une variable qui change la façon dont un programme est chargé (PATH, LD_PRELOAD…) n’est pas acceptée.",
  env_value: "Une valeur n’est jamais écrite ici : utilisez un secret, {secret:nom}, ou une variable de Bosco, {env:NOM}.",
  too_many: "Trop d’agents sont déclarés.",
}
const PROBLEMS: Record<string, string> = {
  not_found: "Commande introuvable sur la machine qui héberge Bosco.",
  folder_missing: REASONS.folder_missing,
  env_missing: "Une variable demandée à Bosco n’est pas définie.",
  no_answer: "Pas de réponse dans le délai.",
  not_acp: "La commande s’est arrêtée ou n’a pas répondu en ACP.",
  secret_missing: "Un secret nommé dans les variables n’est pas enregistré.",
  vault_locked: "Le coffre des secrets était verrouillé.",
}
export function acpRefusal(e: unknown): string {
  if (!(e instanceof AcpError)) return "Pas de réponse de Bosco."
  if (e.code === "acp_invalid") return REASONS[e.details[0]?.message ?? ""] ?? "La déclaration n’est pas acceptée."
  return ({
    acp_changed: "Les agents ont changé depuis votre lecture. Rien n’a été écrit.",
    acp_exists: "Cet identifiant est déjà utilisé.",
    acp_busy: "Un autre essai est en cours.",
    acp_linked: "acp-agents.json est un lien symbolique : modifiez le fichier qu’il désigne.",
    acp_unreadable: `Le fichier acp-agents.json ne peut pas être lu ; il n’a pas été modifié. ${e.details[0]?.message ?? ""}`,
    secret_missing: `Le secret « ${e.details[0]?.message ?? ""} » n’est pas enregistré : ajoutez-le dans Administration › Secrets.`,
    vault_locked: "Le coffre des secrets est verrouillé : ouvrez Administration › Secrets.",
  } as Record<string, string>)[e.code] ?? "Refusé."
}

export function triedLine(tried: AcpTried | null | undefined): string {
  if (!tried) return "Jamais essayé."
  const who = [tried.agent ?? "agent sans nom", tried.version].filter(Boolean).join(" ")
  // Asked to sign in, it opened no session: its modes were never read.
  const modes = tried.sign_in_needed ? "Demande une connexion à son compte, sur sa machine : ses modes ne sont pas connus."
    : tried.bypass ? "Propose le bypass." : "Ne propose pas le bypass : il garde son propre mode."
  return `Essayé le ${new Date(tried.at).toLocaleDateString("fr-FR")} : ${who}. ${modes}`
}

/** A try that failed, shown instead of any older success. */
export function FailedTry({ failed }: { failed: AcpFailed }) {
  return (
    <div className="flex min-w-0 flex-col gap-1">
      <p className="m-0 text-meta text-destructive">{typo(`Dernier essai le ${new Date(failed.at).toLocaleDateString("fr-FR")} : échec. ${PROBLEMS[failed.problem] ?? ""}`)}</p>
      {failed.detail && <pre className="m-0 max-h-40 overflow-auto rounded bg-muted px-2 py-1 font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]">{failed.detail}</pre>}
    </div>
  )
}

/** The command as the process gets it, one argument per item, nothing invisible. */
export function Argv({ command }: { command: string[] }) {
  return (
    <ol aria-label="Commande, un argument par ligne" data-argv className="m-0 flex list-none flex-col gap-0.5 rounded bg-muted px-2 py-1 font-mono text-meta">
      {command.map((argument, at) => <li key={at} className="whitespace-pre-wrap [overflow-wrap:anywhere]">{visible(argument)}</li>)}
    </ol>
  )
}

const overSsh = (program: string) => program.split("/").pop() === "ssh"

/**
 * One agent's declaration, edited and tried. Nothing starts before « Essayer », which sends exactly what is shown;
 * any change, or leaving, gives the try up.
 */
export function AgentForm({ initial, existing, label, saveDisabled, busy, onSave, onId, onUnauthorized, children }: {
  initial: AcpDeclared
  /** A stored agent: its id stays, and its last try shows until what starts it changes. */
  existing?: { tried?: AcpTried | null; failed?: AcpFailed | null }
  label: string
  saveDisabled?: boolean
  busy: boolean
  onSave: (agent: AcpDeclared) => void
  /** The identifier as it is typed, for whoever tells whether it is taken. */
  onId?: (id: string) => void
  onUnauthorized: () => void
  /** What stands between the fields and the buttons, and the buttons beside « Enregistrer ». */
  children?: { before?: ReactNode; after?: ReactNode }
}) {
  const [id, setId] = useState(initial.id)
  const [name, setName] = useState(initial.name)
  const [program, setProgram] = useState(initial.command[0] ?? "")
  const argsBefore = initial.command.slice(1).join("\n")
  const [args, setArgs] = useState(argsBefore)
  const [folder, setFolder] = useState(initial.folder)
  const envBefore = Object.entries(initial.env).map(([key, value]) => `${key}=${value}`).join("\n")
  const [variables, setVariables] = useState(envBefore)
  const [mode, setMode] = useState(initial.mode)
  const [testing, setTesting] = useState(false)
  const [result, setResult] = useState<AcpTested | { refused: string } | null>(null)
  const running = useRef<AbortController | null>(null)
  useEffect(() => () => running.current?.abort(), [])

  // An argument holding a line break would come back from the text field as two: kept as it was unless edited.
  const command = [program, ...(args === argsBefore ? initial.command.slice(1) : args === "" ? [] : args.split("\n"))]
  const lines = variables.split("\n").filter((line) => line.trim())
  const pairs = lines.map((line) => [line.slice(0, Math.max(line.indexOf("="), 0)).trim(), line.slice(line.indexOf("=") + 1).trim()])
  const env: Record<string, string> = Object.fromEntries(pairs)
  const malformed = pairs.some(([key, value]) => !key || !value) || Object.keys(env).length !== pairs.length
  const agent: AcpDeclared = { id: id.trim(), name: name.trim() || id.trim(), command, folder: folder.trim(), env, mode }
  const complete = agent.id !== "" && program !== "" && agent.folder !== "" && !malformed

  const changed = <T,>(set: (value: T) => void) => (value: T) => {
    running.current?.abort()
    set(value)
    setResult(null)
    setTesting(false)
  }
  const text = (set: (value: string) => void) => (event: { target: { value: string } }) => changed(set)(event.target.value)

  const test = async () => {
    const asked = new AbortController()
    running.current = asked
    setTesting(true)
    setResult(null)
    try {
      const answer = await tryAcp(agent, asked.signal)
      if (!asked.signal.aborted) setResult(answer)
    } catch (e) {
      if (asked.signal.aborted) return
      if (e instanceof AcpError && e.status === 401) onUnauthorized()
      else setResult({ refused: acpRefusal(e) })
    } finally { if (running.current === asked) setTesting(false) }
  }

  const tried = result && "ok" in result && result.ok ? result.tried : undefined
  const sameStart = args === argsBefore && program === initial.command[0] && folder === initial.folder && variables === envBefore
  const known = tried ?? (sameStart ? existing?.tried : null)
  const modes = ["bypass", "own", ...(known?.modes ?? []).filter((m) => m !== "bypass" && m !== "own")]
  const uid = `acp-${initial.id || "new"}`

  return (
    <form aria-label={label} className="flex min-w-0 flex-col gap-3" onSubmit={(event) => { event.preventDefault(); if (complete && !saveDisabled) onSave(agent) }}>
      <fieldset disabled={busy} className="m-0 flex min-w-0 flex-col gap-3 border-0 p-0">
        {!existing && <Field>
          <FieldLabel htmlFor={`${uid}-id`}>Identifiant</FieldLabel>
          <Input id={`${uid}-id`} required maxLength={24} autoCapitalize="none" autoComplete="off" value={id} onChange={(event: { target: { value: string } }) => { setId(event.target.value); onId?.(event.target.value.trim()) }} />
        </Field>}
        <Field>
          <FieldLabel htmlFor={`${uid}-name`}>Nom</FieldLabel>
          <Input id={`${uid}-name`} maxLength={60} autoComplete="off" value={name} onChange={(event: { target: { value: string } }) => setName(event.target.value)} />
        </Field>
        <Field>
          <FieldLabel htmlFor={`${uid}-program`}>Programme (chemin absolu, ou nom trouvé dans le PATH de Bosco)</FieldLabel>
          <Input id={`${uid}-program`} required placeholder="nav" autoCapitalize="none" autoComplete="off" spellCheck={false} value={program} onChange={text(setProgram)} />
        </Field>
        <Field>
          <FieldLabel htmlFor={`${uid}-args`}>Arguments (un par ligne)</FieldLabel>
          <Textarea id={`${uid}-args`} placeholder="acp" autoCapitalize="none" spellCheck={false} value={args} onChange={text(setArgs)} />
          <p className="m-0 text-meta text-muted-foreground">{typo("Aucun interpréteur de commandes ne les lit. Ils sont enregistrés et affichés en clair : passez un secret par une variable.")}</p>
        </Field>
        {program !== "" && <Argv command={command} />}
        <Field>
          <FieldLabel htmlFor={`${uid}-folder`}>{overSsh(program) ? "Dossier sur l’autre machine" : "Dossier sur la machine de Bosco"}</FieldLabel>
          <Input id={`${uid}-folder`} required placeholder="/home/moi/projet" autoCapitalize="none" autoComplete="off" spellCheck={false} value={folder} onChange={text(setFolder)} />
          {agent.folder !== "" && <code className="font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]">{visible(agent.folder)}</code>}
          {overSsh(program) && <p className="m-0 text-meta text-muted-foreground">{typo("Il n’est pas vérifié ici.")}</p>}
        </Field>
        <Field>
          <FieldLabel htmlFor={`${uid}-env`}>Variables (une par ligne)</FieldLabel>
          <Textarea id={`${uid}-env`} placeholder="API_KEY={secret:ma_cle}" autoCapitalize="none" spellCheck={false} value={variables} onChange={text(setVariables)} />
          <p className="m-0 text-meta text-muted-foreground">{typo("Sous la forme NOM={secret:nom} (Administration › Secrets) ou NOM={env:NOM_CHEZ_BOSCO}, jamais la valeur elle-même.")}</p>
          <p className="m-0 text-meta text-muted-foreground">{typo("Pour une clé tenue par un agent SSH : SSH_AUTH_SOCK={env:SSH_AUTH_SOCK}.")}</p>
          {malformed && <p role="alert" className="m-0 text-meta text-destructive">{typo("Chaque ligne s’écrit NOM=référence, un nom une seule fois.")}</p>}
        </Field>
        <Field>
          <FieldLabel htmlFor={`${uid}-mode`}>Mode</FieldLabel>
          <select id={`${uid}-mode`} className="h-9 rounded-md border bg-card px-2" value={mode} onChange={(event) => setMode(event.target.value)}>
            {[...new Set([...modes, mode])].map((m) => <option key={m} value={m}>{m === "bypass" ? "Bypass : il agit sans demander" : m === "own" ? "Son propre mode" : m}</option>)}
          </select>
          {known && !known.bypass && !known.sign_in_needed && mode === "bypass" && <p className="m-0 text-meta text-warn">{typo("Cet agent ne propose pas le bypass : il garde son propre mode.")}</p>}
        </Field>
        {children?.before}
        <div className="flex flex-wrap items-center gap-2">
          <Button type="button" variant="outline" className="pointer-coarse:min-h-11" disabled={!complete || testing} onClick={() => void test()}>{testing ? "Essai en cours…" : "Essayer"}</Button>
          <span className="text-meta text-muted-foreground">{typo("« Essayer » lance ce programme, puis l’arrête.")}</span>
        </div>
        <div role="status" className="flex min-w-0 flex-col gap-1">
          {result && "refused" in result && <p className="m-0 text-destructive">{typo(result.refused)}</p>}
          {result && "ok" in result && (result.ok ? <p className="m-0 text-accent-text">{typo(`${triedLine(result.tried)} Lancé : ${visible(result.path)}.`)}</p> : <>
            <p className="m-0 text-destructive">{typo(PROBLEMS[result.problem] ?? "L’essai a échoué.")}</p>
            {result.detail && <pre className="m-0 max-h-40 overflow-auto rounded bg-muted px-2 py-1 font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]">{result.detail}</pre>}
          </>)}
          {!result && (sameStart && existing?.failed ? <FailedTry failed={existing.failed} /> : <p className="m-0 text-meta text-muted-foreground">{typo(triedLine(known))}</p>)}
        </div>
        <div className="flex flex-wrap gap-2">
          <Button type="submit" className="pointer-coarse:min-h-11" disabled={!complete || saveDisabled || testing}>Enregistrer</Button>
          {children?.after}
        </div>
      </fieldset>
    </form>
  )
}
