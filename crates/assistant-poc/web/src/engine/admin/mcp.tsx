import { useEffect, useState, type FormEvent } from "react"
import { Button } from "@/components/ui/button"
import { McpError, mcpRequest, type McpServer, type McpState } from "./mcp-api"

type Pending = { method: string; id?: string; body: Record<string, unknown> }

export function McpScreen({ onSignedOut }: { onSignedOut: () => void }) {
  const [state, setState] = useState<McpState>()
  const [edit, setEdit] = useState<McpServer | "new" | "local">()
  const [error, setError] = useState("")
  const [busy, setBusy] = useState(false)
  const [reload, setReload] = useState(0)
  const [confirmation, setConfirmation] = useState<{ text: string; request: Pending }>()

  useEffect(() => {
    let active = true
    setError("")
    setState(undefined)
    void mcpRequest().then(value => { if (active) setState(value) }, reason => {
      if (!active) return
      if (reason instanceof McpError && reason.status === 401) onSignedOut()
      setError(reason instanceof McpError && reason.code === "mcp_unreadable"
        ? `Vous devez réparer persona-mcp.json avant de continuer. ${reason.message}`
        : "Impossible de charger les serveurs MCP.")
    })
    return () => { active = false }
  }, [onSignedOut, reload])

  async function send(request: Pending) {
    if (!state || busy) return
    setBusy(true)
    setError("")
    setConfirmation(undefined)
    try {
      setState(await mcpRequest(request.method, request.id, { revision: state.revision, ...request.body }))
      setEdit(undefined)
    } catch (reason) {
      if (reason instanceof McpError) {
        if (reason.status === 401) onSignedOut()
        if (reason.code === "mcp_confirm_command") {
          const argv = request.body.command ?? state.servers.find(server => server.id === request.id)?.command
          setConfirmation({ text: `Confirmez cette commande : ${JSON.stringify(argv)}. Elle s’exécutera sur la machine qui héberge l’assistant, avec ses droits.`, request: {
            ...request, body: { ...request.body, confirm_command: true },
          } })
        } else if (reason.code === "mcp_in_use" || reason.code === "mcp_origin_changed") {
          const inUse = reason.code === "mcp_in_use"
          setConfirmation({ text: inUse ? `Des personas utilisent ce serveur. ${reason.message}` : "Voulez-vous envoyer les références d’en-tête à la nouvelle origine ?", request: {
            ...request, body: { ...request.body, [inUse ? "confirm_in_use" : "confirm_origin"]: true },
          } })
        } else if (reason.code === "mcp_changed") setError("Les serveurs MCP ont changé. Vous devez recharger la liste.")
        else if (reason.code === "mcp_unreadable") {
          setState(undefined)
          setError(`Vous devez réparer persona-mcp.json avant de continuer. ${reason.message}`)
        } else setError(reason.code === "mcp_invalid" ? reason.message : "Impossible d’enregistrer ce serveur MCP.")
      } else setError("Impossible de confirmer l’enregistrement. Rechargez la liste.")
    } finally { setBusy(false) }
  }

  function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (!edit) return
    const form = new FormData(event.currentTarget)
    const text = (name: string) => String(form.get(name) ?? "").trim()
    const local = edit === "local" || (typeof edit === "object" && edit.type === "stdio")
    const refs = text(local ? "env" : "headers").split("\n").filter(line => line.trim()).map(line => {
      const equals = line.indexOf("=")
      return equals < 0 ? [] : [line.slice(0, equals).trim(), line.slice(equals + 1).trim()]
    })
    if (refs.some(([name, value]) => !name || !value)) {
      setError("Saisissez un nom et une référence par ligne : Nom=Référence.")
      return
    }
    const url = text("url")
    const args = String(form.get("args") ?? "")
    const command = [String(form.get("program") ?? ""), ...(args === "" ? [] : args.split("\n"))]
    void send({ method: typeof edit === "string" ? "POST" : "PUT", id: typeof edit === "object" ? edit.id : undefined, body: {
      ...(typeof edit === "string" && { id: text("id"), type: local ? "stdio" : "http" }), ...(url && { url }),
      ...(local && { command }), ...(refs.length && { [local ? "env" : "headers"]: Object.fromEntries(refs) }),
      ...Object.fromEntries(["startup_timeout_ms", "call_timeout_ms"].filter(name => text(name)).map(name => [name, Number(text(name))])),
    } })
  }

  return <section className="grid gap-3">
    <h2>Serveurs MCP</h2>
    <p>Vous devez redémarrer l’assistant pour appliquer vos modifications.</p>
    {error && <div role="alert">{error} <Button type="button" onClick={() => { setConfirmation(undefined); setReload(n => n + 1) }}>Recharger la liste</Button></div>}
    {!state && !error && <p role="status">Chargement des serveurs MCP…</p>}
    {state && <>
      {state.servers.length === 0 && <p>Aucun serveur MCP déclaré.</p>}
      <ul className="grid gap-2">{state.servers.map(server => <li key={server.id} className="grid gap-1 rounded border p-3">
        <strong>{server.id}</strong>
        <span>{server.type === "stdio" ? `Commande locale : ${server.program}` : server.origin}</span>
        {server.type === "stdio" && <p>Cette commande s’exécute sur la machine qui héberge l’assistant, avec ses droits.</p>}
        {server.headers.length > 0 && <span>En-têtes définis : {server.headers.map(item => item.name).join(", ")}</span>}
        {server.env.length > 0 && <span>Variables définies : {server.env.map(item => item.name).join(", ")}</span>}
        <div className="flex flex-wrap gap-2">
          <label><input type="checkbox" role="switch" aria-label={`Activer ${server.id}`} checked={server.enabled} disabled={busy || !!confirmation}
            onChange={() => void send({ method: "PATCH", id: server.id, body: { enabled: !server.enabled } })} /> Activé</label>
          <Button disabled={busy || !!confirmation} onClick={() => setEdit(server)}>Modifier {server.id}</Button>
          <Button disabled={busy || !!confirmation} onClick={() => setConfirmation({ text: `Voulez-vous supprimer ${server.id} ?`, request: { method: "DELETE", id: server.id, body: {} } })}>Supprimer {server.id}</Button>
        </div>
      </li>)}</ul>
      <Button disabled={busy || !!confirmation} onClick={() => setEdit("new")}>Ajouter un serveur HTTP</Button>
      <Button disabled={busy || !!confirmation} onClick={() => setEdit("local")}>Ajouter une commande locale</Button>
      {edit && <form key={typeof edit === "string" ? edit : edit.id} className="grid gap-2" onSubmit={save}>
        {typeof edit === "string" && <label>Identifiant <input name="id" required /></label>}
        {edit === "local" || (typeof edit === "object" && edit.type === "stdio") ? <>
          <p>Cette commande s’exécutera sur la machine qui héberge l’assistant, avec ses droits.</p>
          <label>Programme <input name="program" required defaultValue={typeof edit === "object" ? edit.command?.[0] : undefined} /></label>
          <label>Arguments (un par ligne) <textarea name="args" defaultValue={typeof edit === "object" ? edit.command?.slice(1).join("\n") : undefined} /></label>
          <label>Références de variables <textarea name="env" autoComplete="off" /></label>
        </> : <>
          <label>URL <input name="url" type="url" required={edit === "new"} placeholder={edit === "new" ? "https://exemple.fr/mcp" : edit.origin ?? undefined} /></label>
          {edit !== "new" && <p>Laissez l’URL vide pour la conserver.</p>}
          <label>Références d’en-tête <textarea name="headers" autoComplete="off" /></label>
        </>}
        <label>Délai de démarrage (ms) <input name="startup_timeout_ms" type="number" min="1" defaultValue={typeof edit === "object" ? edit.startup_timeout_ms ?? undefined : undefined} /></label>
        <label>Délai d’appel (ms) <input name="call_timeout_ms" type="number" min="1" defaultValue={typeof edit === "object" ? edit.call_timeout_ms ?? undefined : undefined} /></label>
        <p>Saisissez une référence par ligne, par exemple {"Nom={env:JETON}"} ou {"Nom={secret:JETON}"}, sans saisir la valeur du secret.</p>
        <Button type="submit" disabled={busy || !!confirmation}>Enregistrer</Button>
        <Button type="button" onClick={() => setEdit(undefined)}>Annuler la modification</Button>
      </form>}
      {confirmation && <div role="alert" className="grid gap-2">
        {confirmation.text}
        <Button onClick={() => void send(confirmation.request)}>Confirmer</Button>
        <Button onClick={() => setConfirmation(undefined)}>Annuler</Button>
      </div>}
    </>}
  </section>
}
