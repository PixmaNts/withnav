import { useCallback, useEffect, useRef, useState } from "react"
import { InfoIcon, KeyIcon, PlusIcon, TrashIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Callout, Loading } from "../../ui"
import { EngineError } from "../api"
import { deleteAdminSecret, listAdminSecrets, storeAdminSecret, type AdminSecretItem } from "../admin-api"
import { Banner, EmptyState, Group, Hint, PageHead, ReadError, type Notify } from "./parts"
import { dateLabel, describe, explain } from "./shared"

const VAULT: Record<string, { tone: "ok" | "warn" | "bad"; title: string }> = {
  unlocked: { tone: "ok", title: "Coffre déverrouillé." },
  "locked:key_missing": { tone: "warn", title: "Coffre verrouillé : clé absente." },
  "locked:key_wrong": { tone: "bad", title: "Coffre verrouillé : clé incorrecte." },
}

/**
 * The owner's named secrets: the vault state, list names and when each was set, store one value
 * once behind a password field that is cleared afterwards, and delete with confirmation. A
 * value is never shown again, edit controls are disabled while the vault is locked, and the
 * page says where else a secret may be referenced by name.
 */
export function SecretsScreen({ onSignedOut, notify }: { onSignedOut: () => void; notify: Notify }) {
  const [status, setStatus] = useState<"loading" | "ready" | "error">("loading")
  const [loadError, setLoadError] = useState<string | null>(null)
  const [items, setItems] = useState<AdminSecretItem[]>([])
  const [vaultState, setVaultState] = useState("unlocked")
  const [name, setName] = useState("")
  const [value, setValue] = useState("")
  const [busy, setBusy] = useState(false)
  const [confirming, setConfirming] = useState<string | null>(null)
  const [users, setUsers] = useState<string | null>(null)
  const nameField = useRef<HTMLInputElement>(null)
  const valueField = useRef<HTMLInputElement>(null)

  const read = useCallback(async () => {
    setLoadError(null)
    try {
      const listed = await listAdminSecrets()
      setItems(listed.items)
      setVaultState(listed.state)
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

  const locked = vaultState !== "unlocked"
  const vault = VAULT[vaultState] ?? { tone: "warn" as const, title: "Coffre verrouillé." }

  const refresh = async () => {
    const listed = await listAdminSecrets()
    setItems(listed.items)
    setVaultState(listed.state)
  }

  const store = async () => {
    if (busy || locked) return
    setBusy(true)
    notify(null)
    try {
      const applied = await storeAdminSecret(name.trim(), value)
      setName("")
      setValue("")
      await refresh()
      const refused = [...new Set((applied.not_in_service ?? []).map((r) => `${r.server ?? "déclarations"} (${r.why})`))]
      if (applied.telegram_problem) refused.push(`Telegram (${applied.telegram_problem})`)
      notify(refused.length > 0
        ? { tone: "warn", text: `Secret enregistré, mais non mis en service : ${refused.join(" ; ")}. L’ancienne connexion reste en service là où elle existait.` }
        : { tone: "ok", text: "Secret enregistré : sa valeur ne sera plus jamais affichée." })
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      notify({ tone: "bad", text: explain(error).text })
    } finally {
      setBusy(false)
    }
  }

  const remove = async (target: string, confirmed: boolean) => {
    if (busy || locked) return
    setBusy(true)
    notify(null)
    try {
      await deleteAdminSecret(target, confirmed)
      setConfirming(null)
      setUsers(null)
      await refresh()
      notify({ tone: "ok", text: `Secret ${target} supprimé.` })
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      if (error instanceof EngineError && error.code === "secret_in_use") {
        // Each diagnostic reads « code : name ».
        setUsers(error.fields.map((field) => {
          const [kind, named] = field.message.split(" : ")
          return kind === "server" ? `serveur MCP ${named}` : kind === "extension" ? `extension « ${named} »` : named
        }).join(", "))
      } else notify({ tone: "bad", text: explain(error).text })
    } finally {
      setBusy(false)
    }
  }

  // Replacing is storing under the same name: the name is filled and the value field takes focus, so the old
  // value is never needed and never shown.
  const replace = (target: string) => {
    setName(target)
    setValue("")
    window.requestAnimationFrame(() => valueField.current?.focus())
  }

  return (
    <div className="flex flex-col gap-4" data-screen-panel="secrets" data-section="admin-secrets">
      <PageHead title="Secrets" sub="Des noms dans un coffre chiffré. Les valeurs ne sont jamais affichées : vous pouvez les remplacer, pas les relire."
        action={<Button size="sm" data-action="add-secret" disabled={status !== "ready" || locked} onClick={() => nameField.current?.focus()}><PlusIcon aria-hidden />Ajouter un secret</Button>} />
      {status === "loading" && <Loading rows={2} label="Secrets" />}
      {status === "error" && <ReadError title="Impossible de lire les secrets" detail={loadError ?? "Les secrets n’ont pas pu être lus."} onRetry={() => void read()} />}
      {status === "ready" && (
        <>
          <Banner tone={vault.tone} title={vault.title} role={locked ? "alert" : "status"} data-vault-state={vaultState}>
            {locked
              ? <>Les secrets ne peuvent pas être lus ni modifiés tant que le coffre est verrouillé. Fournissez la clé attendue ou initialisez-la avec <code className="font-mono">bosco vault init</code>.</>
              : "Les valeurs sont chiffrées sur le disque ; la clé du coffre n’est jamais dans une sauvegarde."}
          </Banner>
          {items.length === 0 ? (
            <EmptyState icon={<KeyIcon aria-hidden />} title="Aucun secret enregistré" data-section="secrets-empty">
              Ajoutez-en un ci-dessous : une valeur est écrite une fois, puis jamais relue.
            </EmptyState>
          ) : (
            <Group title="Secrets enregistrés" help={`${items.length} nom${items.length > 1 ? "s" : ""}, jamais leur valeur.`}>
              <ul className="m-0 flex list-none flex-col divide-y p-0" data-secret-list>
                {items.map((item) => (
                  <li key={item.name} data-secret={item.name} className="flex flex-col gap-2 px-4 py-2.5">
                    <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
                      <code className="min-w-0 flex-1 basis-48 font-mono font-medium [overflow-wrap:anywhere]">{item.name}</code>
                      <span className="text-meta text-muted-foreground">défini le {dateLabel(item.set_at)}</span>
                      <Button size="sm" variant="outline" disabled={busy || locked} aria-label={`Remplacer le secret ${item.name}`} data-action="replace-secret"
                        onClick={() => replace(item.name)}>Remplacer</Button>
                      <Button size="sm" variant="ghost" disabled={busy || locked}
                        aria-label={`Supprimer le secret ${item.name}`} data-action="delete-secret"
                        onClick={() => { setConfirming(item.name); setUsers(null) }}>
                        <TrashIcon aria-hidden />Supprimer
                      </Button>
                    </div>
                    {confirming === item.name && (
                      <Callout tone="warn" title={`Supprimer le secret ${item.name} ?`}>
                        <p className="m-0">La valeur enregistrée sera effacée ; une configuration qui la nomme ne pourra plus lire ce secret.</p>
                        {users && <p className="m-0 mt-1">Il est utilisé par : {users}. Ces connexions seront retirées.</p>}
                        <div className="mt-2 flex flex-wrap gap-2">
                          <Button size="sm" variant="destructive" disabled={busy || locked} data-action="confirm-delete-secret"
                            onClick={() => void remove(item.name, users !== null)}>
                            <TrashIcon aria-hidden />{users ? "Supprimer quand même" : "Confirmer la suppression"}
                          </Button>
                          <Button size="sm" variant="outline" disabled={busy} data-action="cancel-delete-secret"
                            onClick={() => setConfirming(null)}>
                            Annuler
                          </Button>
                        </div>
                      </Callout>
                    )}
                  </li>
                ))}
              </ul>
            </Group>
          )}
          <section className="flex flex-col gap-3 rounded-xl border bg-card px-4 py-3">
            <h2 className="m-0 font-heading text-body font-semibold">Ajouter ou remplacer un secret</h2>
            <div className="flex flex-wrap items-end gap-2.5">
              <Field className="min-w-44 flex-1">
                <FieldLabel htmlFor="secret-name">Nom du secret</FieldLabel>
                <Input id="secret-name" ref={nameField} data-secret-name value={name} placeholder="mon_secret" disabled={locked} className="font-mono"
                  onChange={(event: { target: { value: string } }) => setName(event.target.value)} />
              </Field>
              <Field className="min-w-64 flex-[2_1_18rem]">
                <FieldLabel htmlFor="secret-value">Valeur</FieldLabel>
                <Input id="secret-value" ref={valueField} type="password" data-secret-value autoComplete="off" value={value} disabled={locked}
                  placeholder="coller la valeur une fois"
                  onChange={(event: { target: { value: string } }) => setValue(event.target.value)} />
              </Field>
              <Button size="sm" disabled={busy || locked} data-action="store-secret" onClick={() => void store()}>
                <KeyIcon aria-hidden />Enregistrer le secret
              </Button>
            </div>
            <Hint>
              {"Ne collez jamais un secret dans la conversation : enregistrez-le ici, puis nommez-le dans une configuration ({secret:nom})."}{" "}
              Un nom accepte les lettres minuscules, les chiffres et « _ » (40 caractères au plus) ; une valeur fait de 1 à 4096 octets.
              La valeur n’est jamais réaffichée ni journalisée.
            </Hint>
          </section>
          <p className="m-0 flex gap-2 rounded-lg bg-muted px-3 py-2.5 text-muted-foreground" data-section="telegram-token-note">
            <InfoIcon aria-hidden className="mt-0.5 size-4 shrink-0" />
            <span>
              Le jeton du bot Telegram se saisit dans l’écran Réglages, sous <a className="text-info underline" href="#administration/reglages/telegram">Configurer Telegram</a> : il y est rangé dans le secret{" "}
              <code className="font-mono">telegram_bot_token</code>. S’il y en a un, l’identifiant systemd <code className="font-mono">telegram-bot-token</code>,
              puis la variable <code className="font-mono">BOSCO_TELEGRAM_BOT_TOKEN</code>, passent avant lui.
            </span>
          </p>
        </>
      )}
    </div>
  )
}
