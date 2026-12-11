import { useEffect, useMemo, useState, type ReactNode } from "react"
import { ChatsCircleIcon, FolderSimpleIcon, PlugsConnectedIcon, WrenchIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import type { SessionListEntry } from "@withnav/chat"
import { Button } from "@/components/ui/button"
import { Callout, Loading } from "../ui"
import { useHashArg } from "../app"
import { assistantSessionClient, listPersonas, personaTools, type GrantedTool, type PersonaTools } from "./conversation-client"
import { DEFAULT_PERSONA, PersonaAvatar, nameOf, openConversation } from "./persona"
import { toolDetail } from "./conversation"

type Roster = { status: "loading" } | { status: "ready"; ids: string[] } | { status: "error"; error: string }
type Detail = { tools: PersonaTools | null; conversations: SessionListEntry[] | null; error: string | null }

/**
 * Personas, read-only: the personas the host serves, and for the one picked its tools, its working folder and its
 * conversations, all read from the routes the Conversation tab already uses. Nothing here edits a persona: the editor
 * of the design reference (role, model, rights, folder, memory) waits for a server route that saves a definition.
 */
export function EnginePersonas({ onUnauthorized }: { onUnauthorized: () => void }) {
  const arg = useHashArg()
  const [roster, setRoster] = useState<Roster>({ status: "loading" })
  useEffect(() => {
    let live = true
    listPersonas(onUnauthorized).then(
      (list) => { if (live) setRoster({ status: "ready", ids: list.map((p) => p.id) }) },
      (e) => { if (live) setRoster({ status: "error", error: e instanceof Error ? e.message : String(e) }) },
    )
    return () => { live = false }
  }, [onUnauthorized])
  if (roster.status === "loading") return <div className="p-6"><Loading rows={3} label="Lecture des personas" /></div>
  if (roster.status === "error") return (
    <div className="p-6"><Callout tone="bad" title="Personas illisibles"><p className="m-0 [overflow-wrap:anywhere]">{roster.error}</p></Callout></div>
  )
  const ids = roster.ids
  const picked = ids.includes(arg) ? arg : ids.includes(DEFAULT_PERSONA) ? DEFAULT_PERSONA : ids[0]
  return (
    <div className="@container flex min-h-full flex-1">
      <div className="flex min-w-0 flex-1 @max-[40rem]:flex-col">
        <nav aria-label="Personas" className="flex w-62 shrink-0 flex-col gap-0.5 border-r bg-sidebar/60 p-2.5 @max-[40rem]:w-full @max-[40rem]:flex-row @max-[40rem]:gap-2 @max-[40rem]:overflow-x-auto @max-[40rem]:border-r-0 @max-[40rem]:border-b">
          <h2 className="m-0 flex items-center px-2 pt-1 pb-2 text-[11px] font-medium tracking-wider text-muted-foreground uppercase @max-[40rem]:hidden">
            Personas<span className="num ml-auto font-normal tracking-normal normal-case">{ids.length}</span>
          </h2>
          {ids.map((id) => (
            <a key={id} href={`#personas/${encodeURIComponent(id)}`} aria-current={id === picked ? "page" : undefined}
              // On a phone the roster is one row: the persona shown stays in view.
              ref={id === picked ? (el) => el?.scrollIntoView?.({ block: "nearest", inline: "nearest" }) : undefined}
              className={cn("flex min-h-11 shrink-0 items-center gap-2.5 rounded-lg border border-transparent px-2.5 py-2 text-foreground no-underline hover:bg-foreground/5 @max-[40rem]:min-w-40 @max-[40rem]:border-border @max-[40rem]:bg-card",
                id === picked && "border-border bg-card shadow-xs hover:bg-card")}>
              <PersonaAvatar persona={id} size="sm" />
              <span className="font-medium">{nameOf(id)}</span>
            </a>
          ))}
          <p className="m-0 px-2 pt-3 text-meta text-muted-foreground @max-[40rem]:hidden">Pour ajouter un persona, demandez-le au Coordinateur dans Conversation. Cette version ne crée ni ne supprime de persona.</p>
        </nav>
        {picked ? <PersonaDetail key={picked} persona={picked} onUnauthorized={onUnauthorized} /> : (
          <div className="p-6 text-muted-foreground">Aucun persona servi par l’assistant.</div>
        )}
      </div>
    </div>
  )
}

function PersonaDetail({ persona, onUnauthorized }: { persona: string; onUnauthorized: () => void }) {
  const [detail, setDetail] = useState<Detail>({ tools: null, conversations: null, error: null })
  useEffect(() => {
    let live = true
    const client = assistantSessionClient(persona, onUnauthorized)
    Promise.all([personaTools(persona, onUnauthorized), client.list()]).then(
      ([tools, conversations]) => { if (live) setDetail({ tools, conversations: conversations.filter((c) => !c.parent_session_id), error: null }) },
      (e) => { if (live) setDetail((d) => ({ ...d, error: e instanceof Error ? e.message : String(e) })) },
    )
    return () => { live = false }
  }, [persona, onUnauthorized])
  const { tools, conversations, error } = detail
  // The model a conversation last used is the one fact the routes give: the persona's configured default is not served.
  const lastModel = conversations?.find((c) => c.model)?.model ?? null
  const groups = useMemo(() => groupTools(tools?.tools ?? []), [tools])
  return (
    <article aria-labelledby="pz-name" className="min-w-0 flex-1 px-7 pb-12 @max-[40rem]:px-4">
      <header className="flex flex-wrap items-end gap-x-4 gap-y-2.5 pt-6 pb-4">
        <PersonaAvatar persona={persona} className="size-10" />
        <div className="min-w-0 flex-[1_1_10rem]">
          <h1 id="pz-name" className="m-0 font-heading text-title font-semibold tracking-tight">{nameOf(persona)}</h1>
          <p className="m-0 font-mono text-meta text-muted-foreground">{persona}</p>
        </div>
        <Button onClick={() => openConversation(persona, null)}><ChatsCircleIcon aria-hidden />Nouvelle conversation</Button>
      </header>
      {error && <Callout tone="bad" title="Lecture incomplète"><p className="m-0 [overflow-wrap:anywhere]">{error}</p></Callout>}
      <Section title="Modèle">
        <p className="m-0">{lastModel ? <>Dernière conversation : <code className="font-mono">{lastModel}</code>.</> : conversations ? "Aucune conversation encore : le modèle se choisit à la première." : "Lecture…"}</p>
        <p className="m-0 text-meta text-muted-foreground">Chaque conversation garde le modèle choisi à son ouverture ; il se change depuis la conversation.</p>
      </Section>
      <Section title="Outils accordés" icon={<WrenchIcon aria-hidden />}>
        {!tools && !error && <p className="m-0 text-muted-foreground">Lecture…</p>}
        {tools && tools.tools.length === 0 && <p className="m-0 text-muted-foreground">Aucun outil : {nameOf(persona)} répond en texte seulement.</p>}
        {groups.map(([group, list]) => (
          <div key={group} className="rounded-xl border bg-card">
            <h3 className="m-0 flex items-center gap-2 border-b px-3 py-2 text-body font-medium">
              {group === "native" ? "Outils de l’assistant" : <><PlugsConnectedIcon aria-hidden className="size-4" />MCP · {group}</>}
              <span className="num ml-auto text-meta font-normal text-muted-foreground">{list.length}</span>
            </h3>
            <ul aria-label={group === "native" ? "Outils de l’assistant" : `Serveur MCP ${group}`} className="m-0 grid list-none gap-x-3 gap-y-1 p-3 @min-[40rem]:grid-cols-2">
              {list.map((t) => <li key={t.name} className="flex min-w-0 flex-col"><code className="truncate font-mono text-meta" title={t.name}>{t.kind === "mcp" ? t.tool : t.name}</code>{t.kind === "mcp" && <span className="text-meta text-muted-foreground">{toolDetail(t)}</span>}</li>)}
            </ul>
          </div>
        ))}
        <p className="m-0 text-meta text-muted-foreground">Un outil sensible peut encore demander votre accord, par une carte dans la conversation.</p>
      </Section>
      <Section title="Dossier de travail" icon={<FolderSimpleIcon aria-hidden />}>
        <p className="m-0"><code className="font-mono [overflow-wrap:anywhere]">{tools?.root ?? "…"}</code></p>
        <p className="m-0 text-meta text-muted-foreground">Le seul dossier où {nameOf(persona)} lit et écrit ses fichiers.</p>
      </Section>
      <Section title="Conversations" icon={<ChatsCircleIcon aria-hidden />}>
        {conversations && conversations.length === 0 && <p className="m-0 text-muted-foreground">Aucune conversation avec {nameOf(persona)}.</p>}
        {conversations && conversations.length > 0 && (
          <ul aria-label={`Conversations avec ${nameOf(persona)}`} className="m-0 flex list-none flex-col gap-1 p-0">
            {conversations.slice(0, 5).map((c) => (
              <li key={c.id}><a href={`#conversation/${encodeURIComponent(persona)}/${encodeURIComponent(c.id)}`} className="text-info no-underline hover:underline">{c.title || "Conversation sans titre"}</a>
                <span className="text-meta text-muted-foreground"> · {c.live ? "active" : "arrêtée"}</span></li>
            ))}
          </ul>
        )}
        {conversations && conversations.length > 5 && <p className="m-0 text-meta text-muted-foreground">Et {conversations.length - 5} autres, dans Conversation.</p>}
      </Section>
      <p className="m-0 border-t pt-4 text-meta text-muted-foreground">Lecture seule pour l’instant : le rôle, le modèle, les droits, le dossier et la mémoire se modifieront ici quand l’assistant saura enregistrer une définition de persona.</p>
    </article>
  )
}

function Section({ title, icon, children }: { title: string; icon?: ReactNode; children: ReactNode }) {
  return (
    <section className="flex flex-col gap-3 border-t py-5">
      <h2 className="m-0 flex items-center gap-2 text-lead font-semibold [&_svg]:size-4 [&_svg]:text-muted-foreground">{icon}{title}</h2>
      {children}
    </section>
  )
}

/** The grants by origin: the assistant's own tools first, then one group per MCP server. */
function groupTools(tools: GrantedTool[]): [string, GrantedTool[]][] {
  const out = new Map<string, GrantedTool[]>()
  for (const t of tools) {
    const key = t.kind === "mcp" ? t.server ?? "?" : "native"
    out.set(key, [...(out.get(key) ?? []), t])
  }
  return [...out.entries()].sort(([a], [b]) => (a === "native" ? -1 : b === "native" ? 1 : a.localeCompare(b)))
}
