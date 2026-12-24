import { useCallback, useEffect, useRef, useState, type ReactNode } from "react"
import { ArrowClockwiseIcon, KeyIcon, PlusIcon, TrashIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Callout, Loading } from "../../ui"
import { EngineError } from "../api"
import {
  detectTelegram, getAdminTelegram, removeTelegramToken, secretUsers, type TelegramTokenApplied, storeTelegramToken, testTelegram, writeAdminTelegram,
  type AdminTelegramCandidate, type AdminTelegramState, type TelegramProbeFailure,
} from "../admin-api"
import { Banner, FieldError, FoldSummary, Group, ReadError, SELECT } from "./parts"
import { describe } from "./shared"

type Draft = {
  enabled: boolean
  owner: string
  privateChat: boolean
  forum: string
  topics: { topic: string; persona: string }[]
}

const draftOf = (state: AdminTelegramState): Draft => ({
  // A channel that does not exist yet starts on: saving it is how the owner turns it on.
  enabled: state.configured ? state.enabled : true,
  owner: state.owner_user_id?.toString() ?? "",
  privateChat: state.configured ? state.chat_id !== null : true,
  forum: state.forum?.chat_id.toString() ?? "",
  topics: state.forum?.topics.map(({ topic, persona }) => ({ topic: String(topic), persona })) ?? [],
})

const PROBE: Record<TelegramProbeFailure, string> = {
  no_token: "Aucun jeton : enregistrez-le d’abord.",
  token_unreadable: "Le jeton ne peut pas être lu (coffre verrouillé ou identifiant illisible).",
  unauthorized: "Telegram refuse ce jeton : vérifiez-le auprès de @BotFather.",
  conflict: "Telegram signale un autre lecteur de ce bot (un autre programme ou un webhook).",
  rate_limited: "Telegram demande d’attendre avant de réessayer.",
  unreachable: "Telegram est injoignable depuis l’hôte de Bosco.",
  refused: "Telegram a refusé la demande.",
}

const integer = (value: string) => /^-?\d{1,15}$/.test(value.trim()) ? Number(value.trim()) : null

/** A code the owner sends to the bot, to tell their own chat from any other; no look-alike characters. */
const newCode = () => Array.from(crypto.getRandomValues(new Uint8Array(6)), (byte) => "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"[byte % 32]).join("")

const CLEARED = "Autre forum : les sujets de l’ancien ont été retirés, leurs numéros ne valent que dans ce forum-là."

/**
 * Configurer Telegram: the bot token, the owner's places and the forum topics, a connection test that sends nothing,
 * and the detection of who wrote to the bot. A detected sender becomes the owner only through the owner's click, and
 * even then nothing is written before « Enregistrer le canal ».
 */
export function TelegramSetup({ settingsSaves, onSignedOut, onSaved, onDirty }: {
  /** How many times the other settings, which share the file, were saved on this page. */
  settingsSaves: number
  onSignedOut: () => void
  onSaved: () => void
  onDirty: (dirty: boolean) => void
}) {
  const [state, setState] = useState<AdminTelegramState | null>(null)
  const [draft, setDraft] = useState<Draft | null>(null)
  const [loadError, setLoadError] = useState<string | null>(null)
  const [token, setToken] = useState("")
  const [confirmRemoval, setConfirmRemoval] = useState(false)
  const [asked, setAsked] = useState<{ text: string; go: () => void } | null>(null)
  const [busy, setBusy] = useState(false)
  const [conflict, setConflict] = useState(false)
  const [errors, setErrors] = useState<Record<string, string>>({})
  const [said, setSaid] = useState<{ where: "token" | "channel" | "test" | "detect"; bad: boolean; text: string } | null>(null)
  const [candidates, setCandidates] = useState<AdminTelegramCandidate[] | null>(null)
  const [code] = useState(newCode)
  // The forum the topic rows belong to: their numbers mean nothing in another one.
  const topicsForum = useRef("")
  const [cleared, setCleared] = useState(false)

  const read = useCallback(async () => {
    setLoadError(null)
    try {
      const next = await getAdminTelegram()
      setState(next)
      setDraft(draftOf(next))
      topicsForum.current = next.forum?.chat_id.toString() ?? ""
      setCleared(false)
      setConflict(false)
      setErrors({})
      setSaid(null)
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) return onSignedOut()
      setLoadError(describe(error))
    }
  }, [onSignedOut])

  useEffect(() => { void read() }, [read])

  // The other settings rewrite the same file: take the new revision, unless the channel itself changed, in which
  // case the old one is kept and the next save is told to reload.
  useEffect(() => {
    if (settingsSaves === 0) return
    getAdminTelegram().then((next) => setState((old) => {
      if (!old) return old
      const same = old.problem === next.problem && JSON.stringify(draftOf(old)) === JSON.stringify(draftOf(next))
      return same ? next : old
    })).catch(() => {}) // Unread, the old revision stays: the save says to reload.
  }, [settingsSaves])

  const dirty = state !== null && draft !== null && JSON.stringify(draft) !== JSON.stringify(draftOf(state))
  useEffect(() => { onDirty(dirty) }, [dirty, onDirty])

  if (loadError) return <ReadError title="Impossible de lire la configuration de Telegram" detail={loadError} onRetry={() => void read()} />
  if (!state || !draft) return <Loading rows={3} label="Telegram" />

  const update = (patch: Partial<Draft>) => {
    setErrors({})
    setDraft({ ...draft, ...patch })
  }
  const run = async (where: "token" | "channel" | "test" | "detect", action: () => Promise<void>) => {
    setBusy(true)
    setSaid(null)
    try {
      await action()
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) return onSignedOut()
      if (error instanceof EngineError && error.code === "settings_changed") setConflict(true)
      else if (error instanceof EngineError && error.fields.length > 0) {
        const placed: Record<string, string> = {}
        for (const field of error.fields) placed[field.path] = field.message
        setErrors(placed)
        setSaid({ where, bad: true, text: "Refusé : rien n’a été écrit." })
      } else setSaid({ where, bad: true, text: `Refusé (${describe(error)}).` })
    } finally {
      setBusy(false)
    }
  }

  // A token stored or removed leaves the channel's draft as typed.
  const adoptToken = (next: AdminTelegramState) => {
    // Only what the token decides: another revision here would let the next save overwrite an unseen change.
    setState({ ...state, token: next.token, channel_running: next.channel_running, start_problem: next.start_problem })
    setToken("")
    setConfirmRemoval(false)
  }
  // Something else may name the token: the change is then asked about, and sent again confirmed.
  const changeToken = (change: (confirmed: boolean) => Promise<TelegramTokenApplied>, done: string, confirmed: boolean) => run("token", async () => {
    try {
      const next = await change(confirmed)
      adoptToken(next)
      const refused = [...new Set((next.not_in_service ?? []).map((r) => `${r.server ?? "déclarations"} (${r.why})`))]
      setSaid(refused.length > 0
        ? { where: "token", bad: true, text: `${done} Non mis en service : ${refused.join(" ; ")}.` }
        : { where: "token", bad: false, text: done })
      setAsked(null)
    } catch (error) {
      if (!(error instanceof EngineError) || error.code !== "secret_in_use") throw error
      setAsked({ text: secretUsers(error), go: () => void changeToken(change, done, true) })
    }
  })
  const storeToken = () => changeToken((confirmed) => storeTelegramToken(token, confirmed), "Jeton enregistré dans le coffre.", false)
  const removeToken = () => changeToken(removeTelegramToken, "Jeton enregistré supprimé.", false)

  const save = () => {
    const owner = integer(draft.owner)
    const forumId = draft.forum.trim() ? integer(draft.forum) : null
    const topics = draft.topics.map(({ topic, persona }) => ({ topic: integer(topic), persona }))
    const wrong: Record<string, string> = {}
    if (owner === null) wrong["/owner_user_id"] = "Saisissez un nombre entier."
    if (draft.forum.trim() && forumId === null) wrong["/forum/chat_id"] = "Saisissez un nombre entier."
    if (topics.some(({ topic }) => topic === null)) wrong["/forum/topics"] = "Chaque numéro de sujet est un nombre entier."
    if (!draft.forum.trim() && topics.length > 0) wrong["/forum/chat_id"] = "Des sujets sont déclarés : saisissez l’identifiant du forum, ou retirez-les."
    if (Object.keys(wrong).length > 0) return setErrors(wrong)
    void run("channel", async () => {
      const next = await writeAdminTelegram(state.revision, {
        enabled: draft.enabled,
        owner_user_id: owner!,
        chat_id: draft.privateChat ? owner : null,
        forum: forumId === null ? null : { chat_id: forumId, topics: topics as { topic: number; persona: string }[] },
      })
      setState(next)
      setDraft(draftOf(next))
      topicsForum.current = next.forum?.chat_id.toString() ?? ""
      setCleared(false)
      setSaid({ where: "channel", bad: false, text: "Canal enregistré." })
      onSaved()
    })
  }

  const test = () => run("test", async () => {
    const result = await testTelegram()
    setSaid(result.ok
      ? { where: "test", bad: false, text: `Jeton valide : bot ${result.bot ? `@${result.bot}` : "reconnu"}. Aucun message envoyé.` }
      : { where: "test", bad: true, text: PROBE[result.reason ?? "refused"] })
  })
  const detect = () => run("detect", async () => {
    setCandidates(null)
    const result = await detectTelegram(code)
    if (result.ok) setCandidates(result.candidates)
    else setSaid({ where: "detect", bad: true, text: PROBE[result.reason ?? "refused"] })
  })

  /** The topic rows once the forum is `forum`: emptied when it is another one. */
  const topicsFor = (forum: string) => {
    const other = topicsForum.current !== "" && forum !== topicsForum.current && draft.topics.length > 0
    topicsForum.current = forum
    if (other) setCleared(true)
    return other ? [] : draft.topics
  }
  const settleForum = () => {
    const forum = draft.forum.trim()
    if (integer(forum) !== null) update({ topics: topicsFor(forum) })
  }
  const choose = (found: AdminTelegramCandidate) => {
    if (found.chat_type !== "supergroup") return update({ owner: String(found.user_id), privateChat: true })
    const forum = String(found.chat_id)
    const topics = topicsFor(forum)
    const add = found.topic !== null && !topics.some((row) => row.topic === String(found.topic))
    update({ owner: String(found.user_id), forum, topics: add ? [...topics, { topic: String(found.topic), persona: "" }] : topics })
  }

  const note = (where: string) => said?.where === where && (
    <p role="status" className={said.bad ? "m-0 text-destructive" : "m-0"}>{said.text}</p>
  )
  const problem = (path: string, id: string) => errors[path] && <FieldError id={id}>{errors[path]}</FieldError>
  const field = (id: string, path: string, label: string, control: (props: Record<string, unknown>) => ReactNode) => (
    <Field className="min-w-44 flex-1">
      <FieldLabel htmlFor={id}>{label}</FieldLabel>
      {control({ id, "aria-invalid": errors[path] ? true : undefined, "aria-describedby": errors[path] ? `${id}-error` : undefined })}
      {problem(path, `${id}-error`)}
    </Field>
  )
  const check = (label: string, checked: boolean, change: (checked: boolean) => void) => (
    <label className="flex items-center gap-2 text-sm pointer-coarse:min-h-11">
      <input type="checkbox" checked={checked} onChange={(event) => change(event.target.checked)} />
      {label}
    </label>
  )

  const steps = (
    <ol className="m-0 flex list-decimal flex-col gap-1 pl-5 text-muted-foreground">
      <li>Dans Telegram, écrivez à @BotFather, envoyez /newbot, choisissez un nom : il vous donne le jeton. Gardez ce bot pour Bosco seul.</li>
      <li>Enregistrez le jeton ci-dessous, puis testez la connexion.</li>
      <li>Envoyez un message à votre bot (bouton « Démarrer »). Pour un forum, ajoutez-y le bot en administrateur et écrivez dans chaque sujet.</li>
      <li>Canal arrêté, utilisez « Détecter » ; sinon, le numéro d’un sujet est celui que porte son lien.</li>
    </ol>
  )
  const locked = state.token.vault !== "unlocked"
  const sourceSaid = {
    credential: "Le jeton vient de l’identifiant systemd « telegram-bot-token ».",
    environment: "Le jeton vient de la variable BOSCO_TELEGRAM_BOT_TOKEN.",
    secret: "Le jeton vient du coffre (secret « telegram_bot_token »).",
    none: "Aucun jeton pour l’instant.",
  }[state.token.source]

  return (
    <Group title="Configurer Telegram" help="Le canal par lequel vous parlez à vos personas depuis Telegram." data-section="telegram-setup">
      <div className="flex flex-col gap-3 px-4 py-3">
        <p className="m-0" data-telegram-running={state.channel_running}>
          {state.channel_running ? "Le canal tourne." : "Le canal ne tourne pas."}
          {" "}Un changement enregistré prend effet aussitôt.
        </p>
        {state.start_problem && (
          <Callout tone="bad" title={state.channel_running ? "Le nouveau réglage n’est pas en service" : "Le canal n’a pas démarré"}>
            {state.channel_running && <p className="m-0">Le canal continue avec le jeton et les réglages d’avant.</p>}
            <p className="m-0 [overflow-wrap:anywhere]">{state.start_problem}</p>
          </Callout>
        )}
        {state.configured ? <details><FoldSummary>Étapes de mise en route</FoldSummary><div className="mt-2">{steps}</div></details> : steps}
      </div>

      <div className="flex flex-col gap-3 px-4 py-3">
        <p className="m-0">{sourceSaid}</p>
        {state.token.problem && <p className="m-0 text-destructive">{state.token.problem}</p>}
        {!state.token.editable && (
          <p className="m-0 text-muted-foreground">Il passe avant le coffre : un jeton saisi ici ne serait pas utilisé. Changez-le là où le service le reçoit, puis redémarrez Bosco.</p>
        )}
        {state.token.editable && locked && (
          <p className="m-0 text-muted-foreground">Le coffre est verrouillé : le jeton ne peut être ni enregistré ni supprimé. Voyez Administration, écran Secrets.</p>
        )}
        {state.token.editable && (
          <div className="flex flex-wrap items-end gap-2.5">
            {field("telegram-token", "/token", "Jeton du bot", (props) => (
              <Input {...props} type="password" autoComplete="off" value={token} disabled={locked} placeholder="coller le jeton une fois"
                onChange={(event: { target: { value: string } }) => { setErrors({}); setToken(event.target.value) }} />
            ))}
            <Button size="sm" disabled={busy || locked || !token.trim()} onClick={() => void storeToken()}><KeyIcon aria-hidden />Enregistrer le jeton</Button>
          </div>
        )}
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="outline" disabled={busy || state.token.source === "none"} onClick={() => void test()}>Tester la connexion</Button>
          {asked && (
            <Callout tone="warn" title="Ce jeton est aussi utilisé ailleurs">
              <p className="m-0">{asked.text}</p>
              <div className="mt-2 flex flex-wrap gap-2">
                <Button size="sm" variant="destructive" disabled={busy} onClick={asked.go}>Continuer quand même</Button>
                <Button size="sm" variant="outline" disabled={busy} onClick={() => setAsked(null)}>Annuler</Button>
              </div>
            </Callout>
          )}
          {state.token.stored && !confirmRemoval && (
            <Button size="sm" variant="ghost" disabled={busy || locked} onClick={() => setConfirmRemoval(true)}><TrashIcon aria-hidden />Supprimer le jeton enregistré</Button>
          )}
          {state.token.stored && confirmRemoval && (
            <>
              <Button size="sm" variant="destructive" disabled={busy || locked} onClick={() => void removeToken()}>Confirmer la suppression</Button>
              <Button size="sm" variant="ghost" onClick={() => setConfirmRemoval(false)}>Garder le jeton</Button>
            </>
          )}
        </div>
        {state.token.source === "none" && <p className="m-0 text-meta text-muted-foreground">Le test demande un jeton.</p>}
        {note("token")}
        {note("test")}
      </div>

      <div className="flex flex-col gap-3 px-4 py-3">
        {state.problem && (
          <Callout tone="bad" title="Le fichier config/telegram.json est refusé">
            <p className="m-0 [overflow-wrap:anywhere]">{state.problem}</p>
            <p className="m-0">La page ne le réécrit pas, pour ne rien perdre : corrigez-le ou déplacez-le, puis rechargez.</p>
          </Callout>
        )}
        {conflict && (
          <Banner tone="warn" title="La configuration de Telegram a changé."
            actions={<Button size="sm" variant="outline" onClick={() => void read()}><ArrowClockwiseIcon aria-hidden />Recharger</Button>}>
            Rien n’a été enregistré.
          </Banner>
        )}
        <div>
          <Button size="sm" variant="outline" disabled={busy || state.channel_running || state.token.source === "none"} onClick={() => void detect()}>Détecter</Button>
          <p className="m-0 mt-1 text-meta text-muted-foreground">
            {state.channel_running
              ? "Le canal lit déjà les messages du bot : pour détecter, désactivez le canal et enregistrez."
              : "Liste qui a écrit au bot (100 messages en attente au plus), sans afficher leur texte ni rien envoyer."}
          </p>
          {!state.channel_running && (
            <p className="m-0 mt-1">
              Pour reconnaître votre conversation, envoyez d’abord à votre bot ce code, seul :{" "}
              <code className="font-mono font-semibold" data-telegram-code>{code}</code>. N’importe qui peut écrire au bot et se
              donner n’importe quel nom : fiez-vous au code, ou à l’identifiant.
            </p>
          )}
          {note("detect")}
        </div>
        {candidates?.length === 0 && <p className="m-0">Personne pour l’instant : envoyez un message au bot, puis recommencez.</p>}
        {candidates && candidates.length > 0 && (
          <ul className="m-0 flex list-none flex-col gap-2 p-0">
            {candidates.map((found) => (
              <li key={`${found.user_id}/${found.chat_id}/${found.topic}`} className="flex flex-col items-start gap-1 rounded-lg border px-3 py-2 [overflow-wrap:anywhere]">
                {/* What the sender cannot choose comes first, each apart from the free text below. */}
                <strong>Identifiant {found.user_id}</strong>
                <span>{found.username ? `@${found.username}` : "sans nom d’utilisateur"}</span>
                <span>« <bdi>{found.name}</bdi> » <span className="text-meta text-muted-foreground">(nom choisi par cette personne)</span></span>
                {found.chat_type === "supergroup" ? (
                  <span>
                    Forum {found.chat_id}{found.topic === null ? "" : `, sujet ${found.topic}`}, titre « <bdi>{found.chat_title ?? ""}</bdi> »
                  </span>
                ) : <span>Conversation privée</span>}
                {found.sent_code && <strong>Cette conversation a envoyé votre code.</strong>}
                <Button size="sm" variant="outline" onClick={() => choose(found)}>C’est moi : identifiant {found.user_id}</Button>
              </li>
            ))}
          </ul>
        )}

        {check("Canal activé", draft.enabled, (enabled) => update({ enabled }))}
        <div className="flex flex-wrap items-start gap-2.5">
          {field("telegram-owner", "/owner_user_id", "Votre identifiant Telegram", (props) => (
            <Input {...props} inputMode="numeric" value={draft.owner} onChange={(event: { target: { value: string } }) => update({ owner: event.target.value })} />
          ))}
          {field("telegram-forum", "/forum/chat_id", "Identifiant du forum (facultatif, -100…)", (props) => (
            <Input {...props} value={draft.forum} onBlur={settleForum} onChange={(event: { target: { value: string } }) => update({ forum: event.target.value })} />
          ))}
        </div>
        {check("Conversation privée avec le bot (son identifiant est le vôtre)", draft.privateChat, (privateChat) => update({ privateChat }))}
        {problem("/chat_id", "telegram-chat-error")}
        <p className="m-0 text-meta text-muted-foreground">Le sujet « Général » du forum est celui du Coordinateur : ne le déclarez pas.</p>
        {cleared && <p role="status" className="m-0">{CLEARED}</p>}
        {draft.topics.map((row, index) => {
          const change = (patch: Partial<Draft["topics"][number]>) => update({ topics: draft.topics.map((other, at) => (at === index ? { ...other, ...patch } : other)) })
          return (
            <div key={index} className="flex flex-wrap items-end gap-2.5">
              <Field className="min-w-28 flex-1">
                <FieldLabel htmlFor={`telegram-topic-${index}`}>Numéro du sujet {index + 1}</FieldLabel>
                <Input id={`telegram-topic-${index}`} inputMode="numeric" value={row.topic} onChange={(event: { target: { value: string } }) => change({ topic: event.target.value })} />
              </Field>
              <Field className="min-w-40 flex-1">
                <FieldLabel htmlFor={`telegram-persona-${index}`}>Persona du sujet {index + 1}</FieldLabel>
                <select id={`telegram-persona-${index}`} className={SELECT} value={row.persona} onChange={(event) => change({ persona: event.target.value })}>
                  <option value="">Choisir…</option>
                  {[...new Set([...state.personas, row.persona].filter(Boolean))].map((id) => <option key={id} value={id}>{id}</option>)}
                </select>
              </Field>
              <Button size="sm" variant="ghost" aria-label={`Retirer le sujet ${index + 1}`} onClick={() => update({ topics: draft.topics.filter((_, at) => at !== index) })}>
                <TrashIcon aria-hidden />
              </Button>
            </div>
          )
        })}
        {problem("/forum/topics", "telegram-topics-error")}
        {problem("", "telegram-document-error")}
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="outline" onClick={() => update({ topics: [...draft.topics, { topic: "", persona: "" }] })}><PlusIcon aria-hidden />Ajouter un sujet</Button>
          <Button size="sm" disabled={busy || conflict || state.problem !== null} onClick={save}>Enregistrer le canal</Button>
        </div>
        {note("channel")}
      </div>
    </Group>
  )
}
