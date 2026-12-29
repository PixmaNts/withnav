import { useCallback, useEffect, useRef, useState, type ReactNode } from "react"
import { ArrowClockwiseIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Callout, Loading } from "../../ui"
import { EngineError, coded } from "../api"
import { getAdminSettings, writeAdminSettings, type AdminAutoTaskSettings, type AdminSettingsState, type AdminTelegramSettings } from "../admin-api"
import { Banner, FieldError, Group, PageHead, ReadError, SaveBar, type Notify } from "./parts"
import { RetentionSection } from "./retention"
import { describe, explain } from "./shared"
import { BackupList } from "./backups"
import { ConversationSettings } from "./conversations"
import { PublicAccessSection } from "./public-access"
import { TimeZoneSection } from "./timezone"
import { TelegramSetup } from "./telegram"
import { WebhookSetup } from "./webhook"
import { Part, PartNav, partHref } from "./settings-parts"

type LimitsDraft = {
  web_url: string
  auto_per_persona: string
  auto_total: string
  auto_per_hour: string
}

function draftFromSettings(settings: AdminSettingsState): LimitsDraft {
  const telegram = settings.telegram
  return {
    web_url: telegram?.web_url ?? "",
    auto_per_persona: String(settings.auto_tasks.per_persona),
    auto_total: String(settings.auto_tasks.total),
    auto_per_hour: String(settings.auto_tasks.per_hour),
  }
}

/** The input each field problem of the settings document belongs to, by the last segment of the engine's path. */
const FIELD_OF: Record<string, string> = {
  web_url: "web_url",
  per_persona: "auto_per_persona", total: "auto_total", per_hour: "auto_per_hour",
}

/**
 * Réglages: the web link of Telegram messages, beside the automatic-task bounds. A save
 * names the revision read and replaces both files; the answer says when it applies, and the screen tells the owner
 * it is in effect at once. Edits wait in a bar until saved or given up; a revision that moved under the page
 * refuses every save until the owner reloads, so nothing newer is overwritten.
 */
export function SettingsScreen({ onSignedOut, notify, onDirty }: { onSignedOut: () => void; notify: Notify; onDirty: (dirty: boolean) => void }) {
  const [status, setStatus] = useState<"loading" | "ready" | "error">("loading")
  const [loadError, setLoadError] = useState<string | null>(null)
  const [settings, setSettings] = useState<AdminSettingsState | null>(null)
  const [draft, setDraft] = useState<LimitsDraft | null>(null)
  const [applies, setApplies] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [conflict, setConflict] = useState(false)
  const [errors, setErrors] = useState<Record<string, string>>({})
  const [retentionDirty, setRetentionDirty] = useState(false)
  const parts = useRef<HTMLDivElement>(null)

  const read = useCallback(async () => {
    setLoadError(null)
    try {
      const next = await getAdminSettings()
      setSettings(next)
      setDraft(draftFromSettings(next))
      setApplies(null)
      setConflict(false)
      setErrors({})
      setStatus("ready")
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      setLoadError(describe(error))
      setStatus("error")
    }
  }, [onSignedOut])

  useEffect(() => { void read() }, [read])

  const dirty = settings !== null && draft !== null && JSON.stringify(draft) !== JSON.stringify(draftFromSettings(settings))
  const [channelDirty, setChannelDirty] = useState(false)
  const [saves, setSaves] = useState(0)
  const [conversationsDirty, setConversationsDirty] = useState(false)
  const [zoneDirty, setZoneDirty] = useState(false)
  const [backupsDirty, setBackupsDirty] = useState(false)
  const [accessDirty, setAccessDirty] = useState(false)
  const anyDirty = dirty || channelDirty || conversationsDirty || retentionDirty || zoneDirty || backupsDirty || accessDirty
  useEffect(() => { onDirty(anyDirty) }, [anyDirty, onDirty])

  // Saving the channel or the time zone writes a file these settings share: take its new revision, keep the fields being edited.
  const channelSaved = async () => {
    try {
      const next = await getAdminSettings()
      setDraft((current) => {
        const fresh = draftFromSettings(next)
        if (!current || !settings) return fresh
        const before = draftFromSettings(settings)
        const edited = (Object.keys(current) as (keyof LimitsDraft)[]).filter((key) => current[key] !== before[key])
        return { ...fresh, ...Object.fromEntries(edited.map((key) => [key, current[key]])) }
      })
      setSettings(next)
      setConflict(false)
      setStatus("ready")
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) onSignedOut()
      else notify({ tone: "bad", text: `Lecture impossible (${describe(error)}) : rechargez la page.` })
    }
  }
  const channel = <TelegramSetup settingsSaves={saves} onSignedOut={onSignedOut} onSaved={() => void channelSaved()} onDirty={setChannelDirty} />

  const update = (patch: Partial<LimitsDraft>) => {
    setErrors({})
    setDraft((current) => (current ? { ...current, ...patch } : current))
  }

  const save = async () => {
    if (!settings || !draft || busy) return
    if (conflict) {
      notify({ tone: "bad", text: "Rien n’a été enregistré : rechargez d’abord, les réglages ont changé ailleurs." })
      return
    }
    const telegram: AdminTelegramSettings | null = settings.telegram === null ? null : {
      web_url: draft.web_url.trim() ? draft.web_url.trim() : null,
    }
    const auto_tasks: AdminAutoTaskSettings = {
      per_persona: Number(draft.auto_per_persona) || 0,
      total: Number(draft.auto_total) || 0,
      per_hour: Number(draft.auto_per_hour) || 0,
    }
    setBusy(true)
    notify(null)
    try {
      const next = await writeAdminSettings(settings.revision, telegram, auto_tasks)
      setSettings(next)
      setDraft(draftFromSettings(next))
      setApplies(next.applies)
      setSaves((count) => count + 1)
      setErrors({})
      notify({ tone: "ok", text: "Réglages enregistrés." })
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      if (error instanceof EngineError && error.status === 409 && error.code === "settings_changed") {
        setConflict(true)
        notify({ tone: "bad", text: "Rien n’a été enregistré : les réglages ont changé depuis votre lecture." })
      } else {
        // A problem the engine names by field is written under that input; the rest stays in the message.
        const placed: Record<string, string> = {}
        const paths = new Set<string>()
        if (error instanceof EngineError) {
          for (const field of error.fields) {
            const target = FIELD_OF[field.path.split("/").pop() ?? ""]
            if (!target) continue
            placed[target] = coded(field)
            paths.add(field.path)
          }
        }
        const refusal = explain(error, paths)
        setErrors(placed)
        notify({ tone: "bad", text: refusal.text })
      }
    } finally {
      setBusy(false)
    }
  }

  if (status === "loading") return <div className="flex flex-col gap-4" data-screen-panel="settings"><PageHead title="Réglages" sub="Combien Bosco travaille seul, et ce qu’il garde." /><Loading rows={3} label="Réglages" /></div>
  if (status === "error" || !settings || !draft) {
    return (
      <div className="flex flex-col gap-4" data-screen-panel="settings" data-section="admin-limits">
        <PageHead title="Réglages" sub="Combien Bosco travaille seul, et ce qu’il garde." />
        <ReadError title="Impossible de lire les réglages" detail={loadError ?? "Les réglages n’ont pas pu être lus."} onRetry={() => void read()} />
        {channel}
      </div>
    )
  }

  const field = (key: string, label: string, control: (props: Record<string, unknown>) => ReactNode, className = "min-w-36") => (
    <Field className={className}>
      <FieldLabel htmlFor={`settings-${key}`}>{label}</FieldLabel>
      {control({ id: `settings-${key}`, "aria-invalid": errors[key] ? true : undefined, "aria-describedby": errors[key] ? `settings-${key}-error` : undefined })}
      {errors[key] && <FieldError id={`settings-${key}-error`}>{errors[key]}</FieldError>}
    </Field>
  )
  const text = (key: keyof LimitsDraft, placeholder: string, extra: Record<string, unknown> = {}) => (props: Record<string, unknown>) => (
    <Input {...props} {...extra} data-setting={key} value={draft[key] as string} placeholder={placeholder}
      onChange={(event: { target: { value: string } }) => update({ [key]: event.target.value })} />
  )
  const number = (key: keyof LimitsDraft) => (props: Record<string, unknown>) => (
    <Input {...props} type="number" data-setting={key} value={draft[key] as string}
      onChange={(event: { target: { value: string } }) => update({ [key]: event.target.value })} />
  )

  return (
    <div ref={parts} className="flex flex-col gap-4" data-screen-panel="settings" data-section="admin-limits">
      <PageHead title="Réglages" sub="Combien Bosco travaille seul, et ce qu’il garde." />
      <PartNav root={parts} ready />
      {conflict && (
        <Banner tone="warn" title="Les réglages ont changé, recharger." data-section="settings-conflict"
          actions={<Button size="sm" variant="outline" data-action="reload" onClick={() => void read()}><ArrowClockwiseIcon aria-hidden />Recharger</Button>}>
          Modifiés ailleurs après l’ouverture de cette page. Enregistrer maintenant écraserait ces changements.
        </Banner>
      )}
      <Part id="fuseau">
        <TimeZoneSection onSignedOut={onSignedOut} notify={notify} onDirty={setZoneDirty} onSaved={() => void channelSaved()} />
      </Part>
      <Part id="lien">
      <Group title="Lien dans Telegram" help="L’adresse de l’interface web, mise dans les messages Telegram.">
        <div className="flex flex-col gap-3 px-4 py-3">
          {settings.telegram === null ? (
            <Callout tone="muted" title="Telegram n’est pas configuré">
              <p className="m-0">
                Ce lien se règle une fois Telegram enregistré dans{" "}
                <a className="text-info underline" href={partHref("telegram")}>Configurer Telegram</a>.
              </p>
            </Callout>
          ) : field("web_url", "URL de l’interface web (facultative)", text("web_url", "https://bosco.example", { className: "font-mono" }))}
        </div>
      </Group>
      </Part>
      <Part id="taches">
      <Group title="Tâches automatiques" help="Ce que les personas lancent sans vous. Au-delà, les tâches restent à faire et partent dès qu’une place se libère.">
        <div className="flex flex-col gap-3 px-4 py-3">
          <div className="flex flex-wrap items-end gap-2.5">
            {field("auto_per_persona", "Par persona à la fois (1 à 100)", number("auto_per_persona"), "min-w-40")}
            {field("auto_total", "Au total à la fois (1 à 100)", number("auto_total"), "min-w-40")}
            {field("auto_per_hour", "Par persona et par heure (1 à 100)", number("auto_per_hour"), "min-w-44")}
          </div>
          <p className="m-0 text-meta text-muted-foreground">
            Ces bornes limitent les démarrages automatiques des personas dont le réglage est activé dans leur définition.
          </p>
        </div>
      </Group>
      {applies === "now" && (
        <p className="m-0" data-applies="now">Appliqué immédiatement.</p>
      )}
      </Part>
      <Part id="conversations">
        <ConversationSettings onSignedOut={onSignedOut} onDirty={setConversationsDirty} />
      </Part>
      <Part id="conservation">
        <RetentionSection onSignedOut={onSignedOut} notify={notify} onDirty={setRetentionDirty} />
      </Part>
      <Part id="sauvegardes">
        <BackupList onSignedOut={onSignedOut} onDirty={setBackupsDirty} onSaved={() => void channelSaved()} />
      </Part>
      <Part id="adresse">
        <PublicAccessSection onSignedOut={onSignedOut} notify={notify} onDirty={setAccessDirty} onSaved={() => void channelSaved()} />
      </Part>
      <Part id="telegram">{channel}</Part>
      <Part id="webhook">
        <WebhookSetup onSignedOut={onSignedOut} />
      </Part>
      <p className="m-0 text-meta text-muted-foreground">Révision {settings.revision}</p>
      {dirty && (
        <SaveBar saving={busy} saveLabel="Enregistrer les réglages" discardLabel="Annuler les modifications des réglages"
          onSave={() => void save()} onDiscard={() => { setDraft(draftFromSettings(settings)); setErrors({}) }} data-section="settings-save-bar">
          Réglages : modifications non enregistrées.
        </SaveBar>
      )}
    </div>
  )
}
