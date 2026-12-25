import { useEffect, useRef, useState, type FormEvent, type ReactNode } from "react"
import { ArrowClockwiseIcon, PlugsIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Textarea } from "@/components/ui/textarea"
import { Callout, Loading } from "../../ui"
import { TokenTarget } from "./address"
import { McpError, mcpRequest, type McpDetail, type McpServer, type McpState } from "./mcp-api"
import { EmptyState, Hint, PageHead, type Notify } from "./parts"

type Pending = { method: string; id?: string; body: Record<string, unknown> }
type Editing = McpServer | "http" | "stdio"
type Confirmation = { title: string; body: ReactNode; action: string; destructive?: boolean; request: Pending }

const HOST_WARNING = "Ce programme s’exécute sur la machine qui héberge Bosco, avec ses droits. Une fois activé, il démarre dès l’enregistrement ou à l’ouverture de la définition d’un persona."

/** Why the service refuses a declaration, by the stable code of its reason (`crates/assistant/API.md`). */
const REASONS: Record<string, string> = {
  not_json: "Le fichier n’est pas un objet JSON valide.",
  server_id: "L’identifiant contient 1 à 24 lettres minuscules, chiffres, « - » ou « _ », sans « __ ».",
  url: "L’adresse commence par http:// ou https://, sans nom d’utilisateur, mot de passe ni référence {env:…}.",
  command: "Le programme est indiqué par son chemin absolu, par exemple /usr/bin/node, et la commande ne contient pas de référence {env:…}.",
  literal_value: "Chaque valeur est une référence, {env:NOM} ou {secret:nom} : n’y écrivez pas le secret lui-même.",
  reference: "Une référence est mal écrite. Utilisez {env:NOM} ou {secret:nom} ; un nom de secret est en minuscules.",
  value_form: "Une valeur est une seule référence, {env:NOM} ou {secret:nom}, éventuellement précédée de Bearer, Basic ou Token et d’une espace. Aucun autre texte n’est accepté : il serait enregistré en clair.",
  loader_name_kept: "Ce serveur garde une variable qui change la façon dont son programme est chargé (PATH, LD_PRELOAD…). Retirez cette variable pour pouvoir modifier la commande ou ses autres variables.",
  loader_name: "Une variable qui change la façon dont un programme est trouvé ou chargé (PATH, LD_PRELOAD, NODE_OPTIONS, PYTHONPATH…) n’est pas acceptée. Indiquez plutôt le chemin complet du programme.",
  secret_missing: "Un secret nommé dans une référence n’est pas enregistré. Ajoutez-le dans l’écran Secrets.",
  secret_unreadable: "Le coffre des secrets ne peut pas être lu. Consultez l’écran Secrets.",
  secret_invalid: "Un secret enregistré contient des caractères refusés à cet endroit. Remplacez-le dans l’écran Secrets.",
  header_name: "Un nom d’en-tête est invalide ou réservé à la connexion elle-même (Host, Accept, Content-Type…).",
  env_name: "Un nom de variable est invalide.",
  timeout: "Un délai est un nombre entier de millisecondes, au moins 1.",
  duplicate_name: "Un même nom est indiqué deux fois. Pour changer une valeur, saisissez sa nouvelle référence sans cocher son retrait.",
  unknown_name: "Un nom à retirer n’existe plus. Rechargez la liste.",
}
const reasonOf = (details: McpDetail[]) => (REASONS[details[0]?.code ?? ""] ?? "La déclaration ne respecte pas le format attendu.")
  + (details[0]?.path ? ` Serveur concerné : ${details[0].path.slice(1)}.` : "")

/** A letter drawn as it is: a basic Latin one with its accents in one character, or a French ligature. */
const accented = (char: string) => /^[œŒæÆ]$/.test(char) || (char.normalize("NFC") === char && /^[A-Za-z]\p{M}+$/u.test(char.normalize("NFD")))

/**
 * `value` as JSON, exact, where only printable ASCII and accented letters are drawn as they are. Anything else could be
 * invisible, reorder the line or look like another letter, and the owner approves a command by reading it.
 */
export const visible = (value: unknown) => (JSON.stringify(value) ?? "").replace(/[^\x20-\x7e]/gu, (char) => accented(char)
  ? char : Array.from({ length: char.length }, (_, at) => `\\u${char.charCodeAt(at).toString(16).padStart(4, "0")}`).join(""))
const visibleName = (name: string) => visible(name).slice(1, -1)

/** Shown where the owner may have scrolled past it, so it takes the focus and comes into view. */
function Focused({ children, ...rest }: { children: ReactNode } & Record<string, unknown>) {
  const box = useRef<HTMLDivElement>(null)
  useEffect(() => box.current?.focus(), [])
  return <div ref={box} tabIndex={-1} className="min-w-0 outline-none" {...rest}>{children}</div>
}

/** The names a variables edit leaves the program with. */
function variablesAfter(server: McpServer | undefined, body: Record<string, unknown>): string[] {
  const removed = (body.remove_env as string[] | undefined) ?? []
  const added = Object.keys((body.env as Record<string, string> | undefined) ?? {})
  return [...new Set([...(server?.env ?? []).map((item) => item.name).filter((name) => !removed.includes(name)), ...added])]
}

/**
 * The MCP servers personas may be granted: list, add, edit, enable, remove. A reference or a whole address is never
 * read back, so what the owner does not type again is kept. Running or changing a program, sending stored headers to
 * another address, and withdrawing a server in use each need a confirmation that says exactly what will happen.
 */
export function McpScreen({ onSignedOut, notify, goSecrets }: { onSignedOut: () => void; notify: Notify; goSecrets: () => void }) {
  const [state, setState] = useState<McpState>()
  const [edit, setEdit] = useState<Editing>()
  const [error, setError] = useState<{ text: string; reload: boolean; secrets?: boolean }>()
  const [busy, setBusy] = useState(false)
  const [reload, setReload] = useState(0)
  const [confirmation, setConfirmation] = useState<Confirmation>()

  const unreadable = (reason: McpError) => {
    setState(undefined)
    setEdit(undefined)
    setError({
      text: `Le fichier persona-mcp.json ne peut pas être utilisé ; il n’a pas été modifié. ${reason.details[0]?.code === "mcp_unreadable" ? "Il n’a pas pu être lu." : reasonOf(reason.details)} Corrigez-le, puis rechargez la liste.`,
      reload: true, secrets: reason.details[0]?.code.startsWith("secret_"),
    })
  }

  useEffect(() => {
    let active = true
    setError(undefined)
    setState(undefined)
    // A form opened on an older read would send back values that changed since.
    setEdit(undefined)
    setConfirmation(undefined)
    void mcpRequest().then((value) => { if (active) setState(value) }, (reason) => {
      if (!active) return
      if (reason instanceof McpError && reason.status === 401) onSignedOut()
      else if (reason instanceof McpError && reason.code === "mcp_unreadable") unreadable(reason)
      else setError({ text: "Impossible de charger les serveurs MCP.", reload: true })
    })
    return () => { active = false }
  }, [onSignedOut, reload])

  /** The confirmation a refusal asks for, or none when it is a plain refusal. */
  function confirmationFor(reason: McpError, request: Pending): Confirmation | undefined {
    const again = (flag: string) => ({ ...request, body: { ...request.body, [flag]: true } })
    const server = state?.servers.find((item) => item.id === request.id)
    if (reason.code === "mcp_confirm_command") {
      const variables = variablesAfter(server, request.body)
      return {
        title: "Autoriser cette commande ?", action: "Autoriser la commande", request: again("confirm_command"),
        body: <>
          <code data-argv className="block rounded bg-muted px-2 py-1 font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]">{visible(request.body.command ?? server?.command)}</code>
          <p className="m-0">{variables.length > 0 ? `Variables transmises : ${variables.map(visibleName).join(", ")}.` : "Aucune variable transmise."}</p>
          <p className="m-0">{HOST_WARNING}</p>
        </>,
      }
    }
    if (reason.code === "mcp_in_use") {
      const named = (code: string) => reason.details.filter((item) => item.code === code).map((item) => item.message).join(", ")
      const personas = named("persona"), workflows = named("workflow")
      const incomplete = reason.details.some((item) => item.code === "incomplete")
      return {
        title: personas || workflows ? "Ce serveur est utilisé" : "Usage impossible à vérifier", action: "Confirmer quand même", destructive: true, request: again("confirm_in_use"),
        body: <>
          {personas && <p className="m-0">Personas : {personas}.</p>}
          {workflows && <p className="m-0">Workflows : {workflows}.</p>}
          {(personas || workflows) && <p className="m-0">Ils n’auront plus ses outils dès leur prochain message.</p>}
          {incomplete && <p className="m-0">La vérification est incomplète : des définitions de personas sont illisibles. D’autres personas utilisent peut-être ce serveur.</p>}
        </>,
      }
    }
    if (reason.code === "mcp_origin_changed") return {
      title: "Envoyer les en-têtes à la nouvelle adresse ?", action: "Envoyer à la nouvelle adresse", request: again("confirm_origin"),
      body: <p className="m-0">Les en-têtes de ce serveur, et les secrets qu’ils désignent, seront envoyés à {visibleName(String(request.body.url))} au lieu de {server?.origin}.</p>,
    }
  }

  async function send(request: Pending) {
    if (!state || busy) return
    setBusy(true)
    setError(undefined)
    setConfirmation(undefined)
    try {
      const next = await mcpRequest(request.method, request.id, { revision: state.revision, ...request.body })
      setState(next)
      setEdit(undefined)
      const refused = next.not_in_service ?? []
      notify(next.servers.some((server) => server.unresolved)
        ? { tone: "warn", text: "Enregistré, mais une référence de secret reste à corriger." }
        : refused.length > 0
          ? { tone: "warn", text: `Enregistré, mais non mis en service : ${[...new Set(refused.map((r) => `${r.server ?? "déclarations"} (${r.why})`))].join(" ; ")}.${refused.every((r) => r.kept_former) ? " L’ancienne connexion reste en service." : ""}` }
          : { tone: "ok", text: "Enregistré. Les conversations ont ce changement dès leur prochain message." })
    } catch (reason) {
      if (!(reason instanceof McpError)) setError({ text: "Réponse perdue : l’enregistrement a peut-être abouti. Rechargez la liste avant de recommencer.", reload: true })
      else if (reason.status === 401) onSignedOut()
      else if (reason.code === "mcp_unreadable") unreadable(reason)
      else {
        const asked = confirmationFor(reason, request)
        if (asked) setConfirmation(asked)
        else if (reason.code === "mcp_changed" || reason.status === 404) setError({ text: "Les serveurs MCP ont changé depuis votre lecture. Rien n’a été écrit. Rechargez la liste ; la saisie en cours sera perdue.", reload: true })
        else if (reason.code === "mcp_exists") setError({ text: "Cet identifiant est déjà utilisé. Choisissez-en un autre ou modifiez le serveur existant.", reload: false })
        else if (reason.code === "vault_locked") setError({ text: "Le coffre des secrets est verrouillé : rien n’a été écrit.", reload: false, secrets: true })
        else if (reason.code === "mcp_rolled_back") setError({ text: "L’enregistrement n’a pas pu être terminé : tout a été annulé.", reload: true })
        else if (reason.code === "mcp_linked") setError({ text: "persona-mcp.json est un lien symbolique : cette page ne le remplace pas. Modifiez directement le fichier qu’il désigne.", reload: false })
        else if (reason.code === "mcp_invalid") setError({ text: `${reasonOf(reason.details)} Rien n’a été écrit.`, reload: reason.details[0]?.code === "unknown_name", secrets: reason.details[0]?.code.startsWith("secret_") })
        else if (reason.code === "malformed") setError({ text: "La demande est trop longue ou mal formée. Rien n’a été écrit.", reload: false })
        else setError({ text: "Impossible d’enregistrer ce serveur MCP. Rechargez la liste pour vérifier son état.", reload: true })
      }
    } finally { setBusy(false) }
  }

  function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (!edit) return
    const form = new FormData(event.currentTarget)
    const raw = (name: string) => String(form.get(name) ?? "").replaceAll("\r\n", "\n")
    const stored = typeof edit === "object" ? edit : undefined
    const local = (stored?.type ?? edit) === "stdio"
    // A map, not an object: `__proto__` is a name like another, and assigning it to an object would lose it.
    const references = new Map<string, string>()
    for (const line of raw("references").split("\n").filter((text) => text.trim())) {
      const equals = line.indexOf("=")
      const name = line.slice(0, Math.max(equals, 0)).trim(), value = line.slice(equals + 1).trim()
      if (!name || !value) return setError({ text: "Saisissez un nom et une référence par ligne : Nom={secret:nom}.", reload: false })
      if (references.has(name)) return setError({ text: REASONS.duplicate_name, reload: false })
      references.set(name, value)
    }
    const body: Record<string, unknown> = stored ? {} : { id: raw("id").trim(), type: edit }
    if (references.size > 0) body[local ? "env" : "headers"] = Object.fromEntries(references)
    const token = local ? "" : raw("token").trim()
    if (token) body.token = { header: raw("token_header").trim() || "Authorization", value: token }
    const removed = form.getAll("remove").map(String)
    if (removed.length > 0) body[local ? "remove_env" : "remove_headers"] = removed
    if (local) {
      // Sent only when edited: one argument holding a line break would come back from the text field as two.
      const program = raw("program"), args = raw("args")
      if (!stored || program !== stored.command?.[0] || args !== argsText(stored)) body.command = [program, ...(args === "" ? [] : args.split("\n"))]
    } else if (raw("url").trim()) body.url = raw("url").trim()
    for (const key of ["startup_timeout_ms", "call_timeout_ms"] as const) {
      const next = raw(key).trim() === "" ? null : Number(raw(key))
      if (next !== (stored?.[key] ?? null)) body[key] = next
    }
    void send({ method: stored ? "PUT" : "POST", id: stored?.id, body })
  }

  const locked = busy || confirmation !== undefined
  const elsewhere = locked || edit !== undefined

  const confirmBox = confirmation && (
    <Focused key={confirmation.action} role="alertdialog" aria-label={confirmation.title}>
      <Callout tone="warn" title={confirmation.title}>
        {confirmation.body}
        <div className="mt-2 flex flex-wrap gap-2">
          <Button size="sm" variant={confirmation.destructive ? "destructive" : "default"} onClick={() => void send(confirmation.request)}>{confirmation.action}</Button>
          <Button size="sm" variant="outline" onClick={() => setConfirmation(undefined)}>Annuler</Button>
        </div>
      </Callout>
    </Focused>
  )
  const errorBox = error && (
    <Focused key={error.text} role="alert">
      <Callout tone="bad">
        <p className="m-0">{error.text}</p>
        {(error.reload || error.secrets) && <div className="mt-1 flex flex-wrap gap-2">
          {error.reload && <Button size="sm" variant="outline" onClick={() => setReload((n) => n + 1)}><ArrowClockwiseIcon aria-hidden />Recharger la liste</Button>}
          {error.secrets && <Button size="sm" variant="outline" onClick={goSecrets}>Ouvrir l’écran Secrets</Button>}
        </div>}
      </Callout>
    </Focused>
  )
  const form = edit && (
    <McpForm key={typeof edit === "string" ? edit : edit.id} edit={edit} locked={locked} onSubmit={save}
      onCancel={() => { setEdit(undefined); setError(undefined) }}>{errorBox}{confirmBox}</McpForm>
  )
  // What answers an action shows where the action was: in the open form, under the server, or above the list.
  const target = confirmation?.request.id

  return (
    <div className="flex min-w-0 flex-col gap-4" data-screen-panel="mcp" data-section="admin-mcp">
      <PageHead title="Serveurs MCP" sub="Les serveurs d’outils que vous pouvez accorder à vos personas. Une modification s’applique dès le prochain message de chaque conversation." />
      {!edit && errorBox}
      {!state && !error && <Loading rows={2} label="Serveurs MCP" />}
      {state && <>
        <div className="flex flex-wrap gap-2">
          <Button size="sm" disabled={elsewhere} onClick={() => { setError(undefined); setEdit("http") }}>Ajouter un serveur HTTP</Button>
          <Button size="sm" variant="outline" disabled={elsewhere} onClick={() => { setError(undefined); setEdit("stdio") }}>Ajouter une commande locale</Button>
        </div>
        {edit && <Hint>Enregistrez ou annulez la saisie en cours pour agir sur un autre serveur.</Hint>}
        {typeof edit === "string" && form}
        {state.servers.length === 0 && (
          <EmptyState icon={<PlugsIcon aria-hidden />} title="Aucun serveur MCP déclaré">Ajoutez-en un, puis accordez ses outils à un persona.</EmptyState>
        )}
        <ul aria-label="Serveurs déclarés" className="m-0 flex list-none flex-col gap-3 p-0">{state.servers.map((server) => (
          <li key={server.id} data-mcp-server={server.id} className="flex min-w-0 flex-col gap-2 rounded-xl border bg-card px-4 py-3">
            <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
              <code className="min-w-0 flex-1 basis-40 font-mono font-medium [overflow-wrap:anywhere]">{server.id}</code>
              <label className="flex items-center gap-2 pointer-coarse:min-h-11">
                <input type="checkbox" role="switch" aria-label={`Activer ${server.id}`} checked={server.enabled} disabled={elsewhere}
                  onChange={() => void send({ method: "PATCH", id: server.id, body: { enabled: !server.enabled } })} />
                {server.enabled ? "Activé" : "Désactivé"}
              </label>
            </div>
            {server.unresolved && (
              <Callout tone="warn" title={server.unresolved.secret && server.unresolved.code === "secret_missing"
                ? `Le secret « ${server.unresolved.secret} » n’est pas enregistré.` : REASONS[server.unresolved.code] ?? "Une référence ne peut pas être résolue."}>
                <p className="m-0">Les personas ne pourront pas démarrer, même si ce serveur est désactivé, tant que sa référence n’est pas corrigée. Corrigez le secret, remplacez la référence ou supprimez ce serveur.</p>
                <div className="mt-1 flex flex-wrap gap-2">
                  <Button size="sm" variant="outline" onClick={goSecrets}>Ouvrir l’écran Secrets</Button>
                  <Button size="sm" variant="outline" disabled={elsewhere} onClick={() => setReload((n) => n + 1)}>Vérifier à nouveau</Button>
                </div>
              </Callout>
            )}
            {server.type === "stdio" ? <>
              <span className="text-meta text-muted-foreground">Programme lancé sur la machine qui héberge Bosco</span>
              <code className="font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]">{visible(server.command)}</code>
            </> : <span className="text-meta text-muted-foreground [overflow-wrap:anywhere]">HTTP : {server.origin}</span>}
            {server.headers.length > 0 && <span className="text-meta [overflow-wrap:anywhere]">En-têtes définis : {server.headers.map((item) => item.name).join(", ")}</span>}
            {server.env.length > 0 && <span className="text-meta [overflow-wrap:anywhere]">Variables définies : {server.env.map((item) => visibleName(item.name)).join(", ")}</span>}
            {typeof edit === "object" && edit.id === server.id ? form : (
              <div className="flex flex-wrap gap-2">
                <Button size="sm" variant="outline" disabled={elsewhere} aria-label={`Modifier ${server.id}`} onClick={() => { setError(undefined); setEdit(server) }}>Modifier</Button>
                <Button size="sm" variant="ghost" disabled={elsewhere} aria-label={`Supprimer ${server.id}`} onClick={() => setConfirmation({
                  title: `Supprimer ${server.id} ?`, action: "Supprimer", destructive: true, request: { method: "DELETE", id: server.id, body: {} },
                  body: <p className="m-0">Sa déclaration et ses références seront effacées. Les secrets enregistrés sont conservés.</p>,
                })}>Supprimer</Button>
              </div>
            )}
            {!edit && target === server.id && confirmBox}
          </li>
        ))}</ul>
      </>}
    </div>
  )
}

const originOf = (url: string) => {
  try { return new URL(url.trim()).origin } catch { return null }
}

const argsText = (server: McpServer) => (server.command ?? []).slice(1).join("\n")

function McpForm({ edit, locked, onSubmit, onCancel, children }: {
  edit: Editing
  locked: boolean
  onSubmit: (event: FormEvent<HTMLFormElement>) => void
  onCancel: () => void
  /** The refusal or the confirmation of this form. */
  children: ReactNode
}) {
  const stored = typeof edit === "object" ? edit : undefined
  const local = (stored?.type ?? edit) === "stdio"
  const names = (local ? stored?.env : stored?.headers) ?? []
  const [url, setUrl] = useState("")
  // A stored address is shown by its origin only, already in ASCII.
  const origin = originOf(url) ?? (url.trim() ? null : stored?.origin)
  return (
    <form aria-label={stored ? `Modifier ${stored.id}` : local ? "Nouvelle commande locale" : "Nouveau serveur HTTP"} onSubmit={onSubmit}
      className="flex min-w-0 flex-col gap-3 border-t pt-3">
      {/* A pending confirmation describes what was sent: the fields stay as they were until it is answered. */}
      <fieldset disabled={locked} className="m-0 flex min-w-0 flex-col gap-3 border-0 p-0">
        {!stored && <Field>
          <FieldLabel htmlFor="mcp-id">Identifiant</FieldLabel>
          <Input id="mcp-id" name="id" required maxLength={24} autoFocus autoCapitalize="none" autoComplete="off" />
        </Field>}
        {local ? <>
          <Hint>{HOST_WARNING}</Hint>
          <Field>
            <FieldLabel htmlFor="mcp-program">Programme (chemin absolu)</FieldLabel>
            <Input id="mcp-program" name="program" required placeholder="/usr/bin/node" autoCapitalize="none" autoComplete="off" defaultValue={stored?.command?.[0]} />
          </Field>
          <Field>
            <FieldLabel htmlFor="mcp-args">Arguments (un par ligne)</FieldLabel>
            <Textarea id="mcp-args" name="args" aria-describedby="mcp-args-clear" autoCapitalize="none" spellCheck={false} defaultValue={stored && argsText(stored)} />
            <p id="mcp-args-clear" className="m-0 text-meta text-muted-foreground">Les arguments sont enregistrés et affichés en clair : n’y mettez pas de mot de passe. Passez un secret par une variable.</p>
          </Field>
        </> : <Field>
          <FieldLabel htmlFor="mcp-url">Adresse</FieldLabel>
          <Input id="mcp-url" name="url" type="url" onChange={(event: { target: { value: string } }) => setUrl(event.target.value)} required={!stored} placeholder={stored ? "Adresse conservée" : "https://exemple.fr/mcp"} aria-describedby={stored && "mcp-url-kept"} />
          {stored && <p id="mcp-url-kept" className="m-0 text-meta text-muted-foreground">Seul le début de l’adresse enregistrée est affiché : {stored.origin}. Laissez ce champ vide pour la conserver entière, ou ressaisissez-la en entier pour la remplacer.</p>}
        </Field>}
        {names.length > 0 && <fieldset className="m-0 flex min-w-0 flex-col gap-1.5 border-0 p-0">
          <legend className="mb-1 p-0 font-medium">{local ? "Variables enregistrées" : "En-têtes enregistrés"}</legend>
          {names.map(({ name }) => (
            <label key={name} className="flex items-start gap-2 pointer-coarse:min-h-11">
              <input type="checkbox" name="remove" value={name} className="mt-1" />
              <span className="min-w-0 [overflow-wrap:anywhere]">Retirer {visibleName(name)}</span>
            </label>
          ))}
          <p className="m-0 text-meta text-muted-foreground">Leurs références ne sont pas réaffichées. Ce que vous ne retirez pas et ne ressaisissez pas est conservé.</p>
        </fieldset>}
        {!local && <>
          {origin && <TokenTarget url={url} origin={origin} />}
          <Field>
            <FieldLabel htmlFor="mcp-token">Jeton (facultatif)</FieldLabel>
            <Input id="mcp-token" name="token" type="password" autoComplete="off" aria-describedby="mcp-token-kept" />
            <p id="mcp-token-kept" className="m-0 text-meta text-muted-foreground">Il est rangé dans les secrets sous un nom tiré de l’identifiant, et l’en-tête le désigne. Ne le recopiez pas dans les en-têtes ci-dessous.</p>
          </Field>
          <Field>
            <FieldLabel htmlFor="mcp-token-header">En-tête du jeton</FieldLabel>
            <Input id="mcp-token-header" name="token_header" placeholder="Authorization" autoCapitalize="none" autoComplete="off" />
          </Field>
        </>}
        <Field>
          <FieldLabel htmlFor="mcp-references">{local ? "Variables à ajouter ou remplacer" : "En-têtes à ajouter ou remplacer"}</FieldLabel>
          <Textarea id="mcp-references" name="references" autoComplete="off" autoCapitalize="none" spellCheck={false}
            placeholder={local ? "API_TOKEN={secret:mon_jeton}" : "Authorization=Bearer {secret:mon_jeton}"} />
          <p className="m-0 text-meta text-muted-foreground">Une par ligne, sous la forme Nom=référence. Une référence désigne un secret de l’écran Secrets ({"{secret:nom}"}) ou une variable de Bosco ({"{env:NOM}"}), jamais la valeur elle-même.</p>
        </Field>
        <Field>
          <FieldLabel htmlFor="mcp-startup">Délai de démarrage (ms)</FieldLabel>
          <Input id="mcp-startup" name="startup_timeout_ms" type="number" inputMode="numeric" min={1} placeholder="10000" defaultValue={stored?.startup_timeout_ms?.toString()} />
        </Field>
        <Field>
          <FieldLabel htmlFor="mcp-call">Délai d’appel (ms)</FieldLabel>
          <Input id="mcp-call" name="call_timeout_ms" type="number" inputMode="numeric" min={1} placeholder="60000" defaultValue={stored?.call_timeout_ms?.toString()} />
        </Field>
        <div className="flex flex-wrap gap-2">
          <Button size="sm" type="submit">Enregistrer</Button>
          <Button size="sm" type="button" variant="outline" onClick={onCancel}>Annuler la saisie</Button>
        </div>
      </fieldset>
      {children}
    </form>
  )
}
