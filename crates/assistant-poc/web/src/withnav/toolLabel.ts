/**
 * What a coordinator tool call is, in plain French, for the folded tool row: a label and one line built from its
 * arguments. The raw tool name and arguments stay inside the unfolded block, never on the folded line.
 *
 * Names: WithNav sends an MCP tool as `mcp__<server>__<tool>` (crates/withnav-harness/src/mcp/tool.rs wire_name; a
 * server id never contains "__"). The prototype's tools come from server `poc`, Thunderbird's from `thunderbird`, but
 * the match is on the tool part whatever the server. WithNav's own tools (read, write, bash…) are matched only when the
 * name has no MCP prefix: an MCP server's own `read` is another tool and gets the generic label.
 *
 * The summary says what is asked, never that it was done (the row's status says that), and only from arguments the owner
 * would recognise: a question, a search, a folder path, a period, a count. No ids, no message bodies, no code, no file
 * content, no URL query (it may carry a token): an id is replaced by the name the prototype state gives it, or dropped.
 */

export type ToolName = { server: string | null; tool: string }

/** `mcp__<server>__<tool>` split into its parts; any other name is a built-in tool. */
export function parseToolName(name: string): ToolName {
  if (name.startsWith("mcp__")) {
    const rest = name.slice(5)
    const cut = rest.indexOf("__")
    if (cut > 0 && cut + 2 < rest.length) return { server: rest.slice(0, cut), tool: rest.slice(cut + 2) }
  }
  return { server: null, tool: name }
}

/** The prototype's proposal tool, bare or from the prototype's own MCP server only: its card can approve a workflow. */
export function isProposalTool(name: string): boolean {
  const { server, tool } = parseToolName(name)
  return tool === "workflow_propose" && (server === null || server === "poc")
}

/** Names for ids the prototype state knows; an id it doesn't know is never shown. */
export type Lookup = { task: (id: string) => string | null; workflow: (id: string) => string | null }
export const noLookup: Lookup = { task: () => null, workflow: () => null }

export type ToolDescription = { label: string; summary: string }

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Args = Record<string, any>
const str = (a: Args, k: string) => (typeof a[k] === "string" ? (a[k] as string).replace(/\s+/g, " ").trim() : "")
const int = (a: Args, k: string) => (typeof a[k] === "number" && Number.isInteger(a[k]) && a[k] >= 0 ? (a[k] as number) : null)
const cap = (t: string, n = 80) => (t.length > n ? `${t.slice(0, n - 1)}…` : t)
const quote = (t: string) => (t ? `« ${cap(t)} »` : "")
/** A path with the home folder as ~, so ~/.assistant reads as it is called. */
const home = (p: string) => cap(p.replace(/^\/home\/[^/]+(?=\/|$)/, "~").replace(/^\/Users\/[^/]+(?=\/|$)/, "~"))
const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`
function day(raw: string): string {
  const d = new Date(raw)
  return raw && !Number.isNaN(d.getTime()) ? new Intl.DateTimeFormat("fr-FR", { day: "numeric", month: "short" }).format(d) : ""
}
function origin(raw: string): string {
  try { const u = new URL(raw); return u.protocol === "http:" || u.protocol === "https:" ? u.host : "" } catch { return "" }
}
const join = (...parts: string[]) => parts.filter(Boolean).join(" · ")

type Spec = (a: Args, l: Lookup) => ToolDescription

const PROTOTYPE: Record<string, Spec> = {
  state: () => ({ label: "État du prototype", summary: "Tâches, workflows et mails enregistrés" }),
  mail_read: (a) => {
    const days = int(a, "days"), limit = int(a, "limit")
    return { label: "Lecture des mails", summary: join(days !== null ? `${plural(days, "dernier jour", "derniers jours")}` : "", limit !== null ? `${limit} au plus` : "") || "Mails récents" }
  },
  mail_ask: (a) => ({ label: "Question sur les mails", summary: quote(str(a, "question")) || "Question sur les mails enregistrés" }),
  workflow_list: () => ({ label: "Liste des workflows", summary: "Workflows enregistrés" }),
  workflow_propose: (a) => ({ label: "Proposition de workflow", summary: quote(str(a, "message")) || "Nouvelle règle à approuver" }),
  task_done: (a, l) => ({ label: "Clôture d’une tâche", summary: quote(l.task(str(a, "task_id")) ?? "") || "Une tâche" }),
  task_reopen: (a, l) => ({ label: "Réouverture d’une tâche", summary: quote(l.task(str(a, "task_id")) ?? "") || "Une tâche" }),
  workflow_enable: (a, l) => ({ label: "Réactivation d’un workflow", summary: quote(l.workflow(str(a, "workflow_id")) ?? "") || "Un workflow" }),
  workflow_disable: (a, l) => ({ label: "Mise en pause d’un workflow", summary: quote(l.workflow(str(a, "workflow_id")) ?? "") || "Un workflow" }),
  workflow_replay: (a, l) => {
    const id = str(a, "workflow_id")
    return { label: "Rejeu des workflows", summary: id ? quote(l.workflow(id) ?? "") || "Un workflow, sur les mails enregistrés" : "Tous les workflows actifs, sur les mails enregistrés" }
  },
  transform: () => ({ label: "Calcul sur des données", summary: "Petit programme local sur les données fournies" }),
}

const THUNDERBIRD: Record<string, Spec> = {
  listAccounts: () => ({ label: "Comptes de messagerie", summary: "Comptes configurés dans Thunderbird" }),
  listFolders: (a) => ({ label: "Dossiers de messagerie", summary: str(a, "folderPath") ? "Sous-dossiers d’un dossier" : "Dossiers des comptes Thunderbird" }),
  searchMessages: (a) => {
    const from = day(str(a, "startDate")), to = day(str(a, "endDate")), max = int(a, "maxResults")
    const period = from && to ? `du ${from} au ${to}` : from ? `depuis le ${from}` : to ? `jusqu’au ${to}` : ""
    return { label: "Recherche de mails", summary: join(quote(str(a, "query")), period, max !== null ? `${max} au plus` : "") || "Mails de la boîte" }
  },
  getMessage: () => ({ label: "Lecture d’un mail", summary: "Un mail de la boîte" }),
}

const WITHNAV: Record<string, Spec> = {
  read: (a) => ({ label: "Lecture d’un fichier", summary: home(str(a, "path")) || "Un fichier" }),
  write: (a) => ({ label: "Écriture d’un fichier", summary: home(str(a, "path")) || "Un fichier" }),
  edit: (a) => ({ label: "Modification d’un fichier", summary: home(str(a, "path")) || "Un fichier" }),
  grep: (a) => ({ label: "Recherche dans les fichiers", summary: join(quote(str(a, "pattern")), str(a, "path") ? `dans ${home(str(a, "path"))}` : "") || "Un texte" }),
  glob: (a) => ({ label: "Recherche de fichiers", summary: quote(str(a, "pattern")) || "Des fichiers" }),
  fetch: (a) => ({ label: "Lecture d’une page web", summary: origin(str(a, "url")) || "Une page web" }),
  bash: (a) => ({ label: "Commande", summary: cap(str(a, "command")) || "Une commande" }),
  ask: (a) => ({ label: "Question pour vous", summary: quote(str(a, "question")) || "Une question" }),
  skill: (a) => ({ label: "Compétence", summary: quote(str(a, "name")) || "Une compétence" }),
}

export function describeTool(name: string, args: unknown, lookup: Lookup = noLookup): ToolDescription {
  const a: Args = args !== null && typeof args === "object" && !Array.isArray(args) ? (args as Args) : {}
  const { server, tool } = parseToolName(name)
  // Own keys only, so a name like "toString" or "__proto__" is an unknown tool, not an object method.
  const pick = (table: Record<string, Spec>) => (Object.hasOwn(table, tool) ? table[tool] : undefined)
  const spec = pick(PROTOTYPE) ?? pick(THUNDERBIRD) ?? (server === null ? pick(WITHNAV) : undefined)
  if (spec) {
    try { return spec(a, lookup) } catch { /* malformed arguments: generic below */ }
  }
  return { label: "Action", summary: server ? "Outil d’un service connecté" : "Outil du coordinateur" }
}

/** The services the coordinator's MCP tools come from, by server id; any other server is named generically. */
const SERVERS: Record<string, string> = { thunderbird: "Thunderbird", poc: "prototype" }
export const serverLabel = (server: string) => (Object.hasOwn(SERVERS, server) ? SERVERS[server] : "service connecté")

/**
 * A permission request's reason in French when it is one the server writes in English and this page knows
 * (crates/withnav-harness/src/permission/decide.rs); null for any other, which is then shown as the server wrote it.
 */
const REASONS: Record<string, string> = { "no permission rule covers this call": "Aucune règle ne couvre cette action" }
export const reasonFr = (reason: string) => (Object.hasOwn(REASONS, reason.trim()) ? REASONS[reason.trim()] : null)

/**
 * The "Toujours" answer in plain French, from the server's label `Always (<scope>): <action> <resource>`
 * (crates/withnav-harness/src/agent/authorize.rs always_label). Only one rule on a known tool is translated: several rules,
 * another form or an unknown tool get a sentence that promises nothing beyond "the rule the server proposes". Global
 * scope adds no words; a project or agent scope says it is limited to it.
 */
export function alwaysFr(label: string): string {
  const generic = "Toujours autoriser selon la règle proposée par le serveur, sans redemander"
  const m = /^Always \((global|project|agent)\): (\S+)(?: (.+))?$/.exec(label.trim())
  if (!m || (m[3] ?? "").includes(";")) return generic
  const [, scope, action, resource = ""] = m
  const d = describeTool(action, undefined)
  if (d.label === "Action") return generic
  const { server } = parseToolName(action)
  const where = server ? ` (${serverLabel(server)})` : ""
  const what = resource && resource !== "*" ? ` pour « ${home(resource.trim())} »` : ""
  const limit = scope === "project" ? " dans ce projet" : scope === "agent" ? " pour cet agent" : ""
  return `Toujours autoriser « ${d.label} »${where}${what}${limit}, sans redemander`
}

/** WithNav's own file and shell tools: the only ones whose permission card names the folder they act in. */
const FILE_TOOLS = new Set(["read", "write", "edit", "grep", "glob", "bash"])
export const isFileTool = (name: string) => { const { server, tool } = parseToolName(name); return server === null && FILE_TOOLS.has(tool) }

/** Whether this page knows the tool (so its permission sentence says what it does rather than listing arguments). */
export function isKnownTool(name: string): boolean {
  const { server, tool } = parseToolName(name)
  return Object.hasOwn(PROTOTYPE, tool) || Object.hasOwn(THUNDERBIRD, tool) || (server === null && Object.hasOwn(WITHNAV, tool))
}

/**
 * The permission card's sentence: the action and its object, built from the tool and its arguments with the same
 * vocabulary as the tool rows. "(lecture seule)" is said only of calls that change nothing (Thunderbird's listings, the
 * prototype's state and workflow list); never of a call that writes, classifies, sends or runs something.
 */
const SENTENCE: Record<string, (a: Args, l: Lookup) => string> = {
  // Thunderbird (read tools only are admitted by the prototype).
  listAccounts: () => "Lister tes comptes de messagerie (lecture seule)",
  listFolders: (a) => (str(a, "folderPath") ? "Lister les sous-dossiers d’un dossier de ta messagerie (lecture seule)" : "Lister les dossiers de ta messagerie (lecture seule)"),
  searchMessages: (a) => {
    const q = str(a, "query")
    if (q) return `Chercher dans tes mails : ${quote(q)}`
    const from = day(str(a, "startDate")), to = day(str(a, "endDate"))
    return `Chercher dans tes mails${from && to ? ` du ${from} au ${to}` : from ? ` depuis le ${from}` : to ? ` jusqu’au ${to}` : ""}`
  },
  getMessage: () => "Lire un mail",
  // The prototype's tools.
  state: () => "Lire l’état du prototype (lecture seule)",
  workflow_list: () => "Lister les workflows (lecture seule)",
  mail_read: (a) => {
    const days = int(a, "days"), limit = int(a, "limit")
    return `Lire et classer tes mails${days !== null ? ` des ${plural(days, "dernier jour", "derniers jours")}` : " récents"}${limit !== null ? ` (${limit} au plus)` : ""}`
  },
  mail_ask: (a) => (str(a, "question") ? `Poser une question sur tes mails : ${quote(str(a, "question"))}` : "Poser une question sur tes mails"),
  workflow_propose: (a) => (str(a, "message") ? `Proposer un workflow : ${quote(str(a, "message"))}` : "Proposer un workflow"),
  task_done: (a, l) => { const t = l.task(str(a, "task_id")); return t ? `Clôturer la tâche ${quote(t)}` : "Clôturer une tâche" },
  task_reopen: (a, l) => { const t = l.task(str(a, "task_id")); return t ? `Rouvrir la tâche ${quote(t)}` : "Rouvrir une tâche" },
  workflow_enable: (a, l) => { const w = l.workflow(str(a, "workflow_id")); return w ? `Réactiver le workflow ${quote(w)}` : "Réactiver un workflow" },
  workflow_disable: (a, l) => { const w = l.workflow(str(a, "workflow_id")); return w ? `Mettre en pause le workflow ${quote(w)}` : "Mettre un workflow en pause" },
  workflow_replay: (a, l) => {
    const id = str(a, "workflow_id")
    if (!id) return "Rejouer tous les workflows actifs sur les mails enregistrés"
    const w = l.workflow(id)
    return w ? `Rejouer le workflow ${quote(w)} sur les mails enregistrés` : "Rejouer un workflow sur les mails enregistrés"
  },
  transform: () => "Lancer un petit calcul local sur des données",
}
const WITHNAV_SENTENCE: Record<string, (a: Args) => string> = {
  read: (a) => (str(a, "path") ? `Lire le fichier ${home(str(a, "path"))}` : "Lire un fichier"),
  write: (a) => (str(a, "path") ? `Écrire le fichier ${home(str(a, "path"))}` : "Écrire un fichier"),
  edit: (a) => (str(a, "path") ? `Modifier le fichier ${home(str(a, "path"))}` : "Modifier un fichier"),
  grep: (a) => `Chercher ${quote(str(a, "pattern")) || "un texte"} dans les fichiers${str(a, "path") ? ` de ${home(str(a, "path"))}` : ""}`,
  glob: (a) => (str(a, "pattern") ? `Chercher les fichiers ${quote(str(a, "pattern"))}` : "Chercher des fichiers"),
  fetch: (a) => (origin(str(a, "url")) ? `Lire une page du site ${origin(str(a, "url"))}` : "Lire une page web"),
  bash: () => "Exécuter une commande",
  ask: (a) => (str(a, "question") ? `Te poser une question : ${quote(str(a, "question"))}` : "Te poser une question"),
  skill: (a) => (str(a, "name") ? `Utiliser la compétence ${quote(str(a, "name"))}` : "Utiliser une compétence"),
}

export function permissionSentence(name: string, args: unknown, lookup: Lookup = noLookup): string {
  const a: Args = args !== null && typeof args === "object" && !Array.isArray(args) ? (args as Args) : {}
  const { server, tool } = parseToolName(name)
  try {
    if (Object.hasOwn(SENTENCE, tool) && (Object.hasOwn(PROTOTYPE, tool) || Object.hasOwn(THUNDERBIRD, tool))) return SENTENCE[tool](a, lookup)
    if (server === null && Object.hasOwn(WITHNAV_SENTENCE, tool)) return WITHNAV_SENTENCE[tool](a)
  } catch { /* malformed arguments: generic below */ }
  return server ? `Utiliser un outil de ${serverLabel(server)}` : "Utiliser un outil du coordinateur"
}

/** A key whose value may be a credential: its value is never shown, even in the short list. */
const SECRET_KEY = /token|secret|passw|api[_-]?key|auth|credential|cookie|session|bearer|private/i

/**
 * An unknown tool's arguments as a short "key: value" list for the card's main view, never raw JSON: at most six keys,
 * values cut to 60 characters, nested values summarised, and any key that looks like a credential masked. The raw JSON
 * stays under Détails techniques.
 */
export function argList(args: unknown): { key: string; value: string }[] {
  if (args === null || typeof args !== "object" || Array.isArray(args)) return []
  return Object.entries(args as Args).slice(0, 6).map(([key, v]) => {
    const k = cap(key.replace(/\s+/g, " "), 40)
    if (SECRET_KEY.test(key)) return { key: k, value: "•••• (masqué)" }
    const value = typeof v === "string" ? cap(v.replace(/\s+/g, " ").trim(), 60) || "(vide)"
      : typeof v === "number" || typeof v === "boolean" ? String(v)
        : v === null ? "(aucune)"
          : Array.isArray(v) ? plural(v.length, "élément")
            : `${plural(Object.keys(v as object).length, "champ")}`
    return { key: k, value }
  })
}
