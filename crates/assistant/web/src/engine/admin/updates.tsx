import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react"
import { ArrowClockwiseIcon, ArrowCircleDownIcon, ClockIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Markdown } from "../../lib/markdown"
import { Callout, Loading } from "../../ui"
import { EngineError } from "../api"
import { getUpdate, getUpdateStatus, installUpdate, type UpdateStatus, type UpdateView } from "../admin-api"
import { Banner, Hint, PageHead, ReadError, type Notify } from "./parts"
import { dateLabel, describe } from "./shared"
import { setHostChannel } from "../restart"

/**
 * Administration › Mises à jour: the release offered with its changelog, « Installer » or « Plus tard », and the
 * install's steps as the service's helper reports them. The helper runs apart from the service, so the page keeps
 * reading its status while the service restarts, and reloads itself once the new release answers.
 */

/** Where the hash opens this screen: `#administration/mises-a-jour`, the header pill's link. */
export const UPDATES_HASH = "#administration/mises-a-jour"

// « Plus tard » hides the header pill for that one version: the next release shows it again.
const LATER_KEY = "withnav.update.later"
const LATER_EVENT = "withnav-update-later"
const readLater = () => { try { return localStorage.getItem(LATER_KEY) } catch { return null } }
const subscribeLater = (cb: () => void) => {
  window.addEventListener(LATER_EVENT, cb)
  window.addEventListener("storage", cb)
  return () => { window.removeEventListener(LATER_EVENT, cb); window.removeEventListener("storage", cb) }
}
export function deferUpdate(version: string) {
  try { localStorage.setItem(LATER_KEY, version) } catch { /* private mode: the pill simply stays */ }
  window.dispatchEvent(new Event(LATER_EVENT))
}
export const useDeferredUpdate = () => useSyncExternalStore(subscribeLater, readLater, () => null)

/**
 * The release offered to this host, read once when the page opens: the header pill and the sub-navigation badge.
 * A host that cannot update itself, or a read that fails, offers nothing; it never shows an error of its own.
 */
export function useUpdateOffer(onSignedOut: () => void): { version: string | null; deferred: boolean } {
  const [version, setVersion] = useState<string | null>(null)
  useEffect(() => {
    let live = true
    getUpdate().then(
      (view) => { if (live) { setHostChannel(view.channel); setVersion(view.available && view.latest ? view.latest.version : null) } },
      (e: unknown) => { if (live && e instanceof EngineError && e.status === 401) onSignedOut() },
    )
    return () => { live = false }
  }, [onSignedOut])
  const later = useDeferredUpdate()
  return { version, deferred: version !== null && later === version }
}

/** The header's notice of a release to install; hidden after « Plus tard » for that version. */
export function UpdatePill({ version, compact }: { version: string; compact?: boolean }) {
  const label = `${version} disponible`
  return (
    <a href={UPDATES_HASH} data-section="update-pill" aria-label={compact ? `Mise à jour : ${label}` : undefined}
      className={cn("inline-flex min-h-8 shrink-0 items-center gap-1.5 rounded-full border border-primary/45 bg-tint px-2.5 text-meta font-medium text-accent-text no-underline hover:bg-tint/80 pointer-coarse:min-h-11",
        compact && "px-2")}>
      <span aria-hidden className="size-2 rounded-full bg-primary" />
      {compact ? <ArrowCircleDownIcon aria-hidden className="size-4" /> : label}
    </a>
  )
}

const STEPS: { step: string; label: string }[] = [
  { step: "download", label: "Téléchargement" },
  { step: "signature", label: "Vérification de la signature" },
  { step: "install", label: "Installation" },
  { step: "restart", label: "Redémarrage du service" },
  { step: "health", label: "Contrôle de santé" },
  { step: "done", label: "Rechargement de la page" },
]
const stepLabel = (step: string | undefined) => STEPS.find((entry) => entry.step === step)?.label.toLowerCase() ?? step ?? "inconnue"
/** A step still moving: an in-progress step whose helper is gone (`stale`) never will. */
const running = (status: UpdateStatus | null) => status !== null && !status.stale && ["download", "signature", "install", "restart", "health"].includes(status.step)
const INTERRUPTED = "interrupted:"

/** Why this host never updates itself, in the owner's words. */
function Disabled({ view }: { view: UpdateView }) {
  if (view.channel.state !== "disabled") return null
  const { reason, command } = view.channel
  if (reason === "dev_build") return (
    <Callout title="Version de développement">
      <span data-update-disabled="dev_build">Cette installation a été compilée hors du flux de publication : elle ne se met jamais à jour toute seule,
        pour ne pas remplacer vos modifications locales. Mettez-la à jour depuis le dépôt.</span>
    </Callout>
  )
  if (reason === "nix_package") return (
    <Callout title="Installé par NixOS">
      <span data-update-disabled="nix_package">La page ne propose pas de mise à jour ici : votre configuration NixOS s’en charge. Mettez-y à jour l’entrée qui fournit Bosco, puis lancez <code className="font-mono">nixos-rebuild switch</code>.</span>
    </Callout>
  )
  if (reason === "no_release_key") return (
    <Callout tone="warn" title="Aucune clé de publication">
      <span data-update-disabled="no_release_key">Cette version ne contient pas la clé publique qui vérifie les signatures des versions publiées :
        aucune mise à jour ne peut être vérifiée, donc aucune n’est proposée.</span>
    </Callout>
  )
  if (reason === "not_under_service") return (
    <Callout title="Redémarrez à la main">
      <span data-update-disabled="not_under_service">Bosco ne tourne pas sous son service systemd (il a été lancé depuis un terminal ou tmux) :
        installez la nouvelle version vous-même puis redémarrez-le à la main.</span>
    </Callout>
  )
  if (reason === "service_outdated") return (
    <Callout tone="warn" title="Service à réinstaller">
      <span data-update-disabled="service_outdated">Le service démarre un chemin fixe au lieu du lien <code className="font-mono">bin/current</code> :
        une mise à jour ne changerait pas ce qu’il lance. Réinstallez-le une fois, sur la machine de Bosco :</span>
      {command && <pre className="mt-2 mb-0 overflow-x-auto rounded-md bg-muted px-3 py-2 font-mono text-meta"><code data-update-command>{command}</code></pre>}
    </Callout>
  )
  return <Callout title="Mises à jour désactivées"><span data-update-disabled={reason}>{view.channel.detail}</span></Callout>
}

function Progress({ status, reconnecting }: { status: UpdateStatus; reconnecting: boolean }) {
  const at = STEPS.findIndex((entry) => entry.step === status.step)
  const restarting = status.step === "restart" || status.step === "health" || reconnecting
  return (
    <section aria-live="polite" data-section="update-progress" className="flex flex-col gap-3 rounded-xl border bg-card p-4">
      <h2 className="m-0 font-heading text-body font-semibold">Installation de {status.version}</h2>
      <ol className="m-0 flex list-none flex-col gap-2 p-0">
        {STEPS.map((entry, index) => {
          const state = index < at ? "done" : index === at ? "run" : "todo"
          return (
            <li key={entry.step} data-step={entry.step} data-state={state} className={cn("flex items-center gap-2.5", state === "todo" && "text-muted-foreground")}>
              <span aria-hidden className={cn("size-3.5 shrink-0 rounded-full border-2",
                state === "done" && "border-ok bg-ok", state === "run" && "animate-spin border-primary border-t-transparent motion-reduce:animate-none", state === "todo" && "border-border")} />
              <span>{entry.label}</span>
              <span className="sr-only">{state === "done" ? " : fait" : state === "run" ? " : en cours" : " : à venir"}</span>
            </li>
          )
        })}
      </ol>
      <Hint>{restarting
        ? "Le service redémarre : la connexion coupe quelques secondes, puis cette page se recharge toute seule. Ne fermez rien."
        : "Vous pouvez continuer à naviguer ; rien ne s’interrompt avant le redémarrage."}</Hint>
    </section>
  )
}

function Failure({ status }: { status: UpdateStatus }) {
  const restored = status.restored
  const lines: string[] = []
  if (restored?.pointer) lines.push(`le lien bin/current pointe de nouveau sur ${status.pointer ?? status.from ?? "la version précédente"}`)
  if (status.reason?.startsWith(INTERRUPTED)) return (
    <Banner tone="bad" data-section="update-failed"
      title={`La mise à jour vers ${status.version ?? "la nouvelle version"} a été interrompue à l’étape « ${stepLabel(status.failed_step)} ».`}>
      Le programme d’installation s’est arrêté avant la fin (redémarrage de la machine, processus tué) et rien n’a été remis en place automatiquement.
      {status.pointer ? <> Aujourd’hui, <code className="font-mono">bin/current</code> pointe sur <code className="font-mono">{status.pointer}</code>.</> : null}
      {" "}Vous pouvez relancer l’installation.
    </Banner>
  )
  if (restored?.database) lines.push("la base engine.db d’avant la migration a été remise en place (la base migrée est gardée à côté)")
  const touched = status.failed_step === "restart" || status.failed_step === "health"
  return (
    <Banner tone="bad" data-section="update-failed"
      title={`La mise à jour vers ${status.version ?? "la nouvelle version"} a échoué à l’étape « ${stepLabel(status.failed_step)} ».`}>
      {status.reason && <>{status.reason}. </>}
      {!touched
        ? "Rien n’a été modifié : la version installée continue de tourner."
        : <>
          {lines.length > 0 ? `Remis en place : ${lines.join(" ; ")}. ` : "Rien n’a pu être remis en place automatiquement. "}
          {restored?.previous_running
            ? `${status.from ?? "La version précédente"} répond de nouveau.`
            : <>La version précédente ne répond pas : vérifiez le service (<code className="font-mono">journalctl --user -u bosco</code>).</>}
        </>}
    </Banner>
  )
}

const megabytes = (bytes: number) => `${(bytes / 1_000_000).toLocaleString("fr-FR", { maximumFractionDigits: 1 })} Mo`

export function UpdatesScreen({ onSignedOut, notify, reload = () => location.reload(), pollMs = 2000 }: {
  onSignedOut: () => void
  notify: Notify
  reload?: () => void
  pollMs?: number
}) {
  const [view, setView] = useState<UpdateView | null>(null)
  const [readError, setReadError] = useState<string | null>(null)
  const [status, setStatus] = useState<UpdateStatus | null>(null)
  const [reconnecting, setReconnecting] = useState(false)
  const [busy, setBusy] = useState(false)
  const later = useDeferredUpdate()
  const reloaded = useRef(false)

  const read = useCallback(async (refresh = false) => {
    setReadError(null)
    try {
      const [next, current] = await Promise.all([getUpdate(refresh), getUpdateStatus()])
      setHostChannel(next.channel)
      setView(next)
      setStatus(current)
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      setReadError(describe(e))
    }
  }, [onSignedOut])
  useEffect(() => { void read() }, [read])

  // While an install runs, its status is read again and again; a failed read is the service restarting.
  const inProgress = running(status)
  useEffect(() => {
    if (!inProgress) return
    let live = true
    const timer = setInterval(() => {
      getUpdateStatus().then(
        (next) => { if (!live) return; setReconnecting(false); setStatus(next) },
        (e: unknown) => {
          if (!live) return
          if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
          setReconnecting(true)
        },
      )
    }, pollMs)
    return () => { live = false; clearInterval(timer) }
  }, [inProgress, pollMs, onSignedOut])

  // The new release answered: the page it serves is the one to show.
  const installedNow = status?.step === "done" && view !== null && status.version !== view.current
  useEffect(() => {
    if (!installedNow || reloaded.current) return
    reloaded.current = true
    reload()
  }, [installedNow, reload])

  const install = async (version: string) => {
    if (busy) return
    setBusy(true)
    try {
      setStatus(await installUpdate(version))
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      const text = e instanceof EngineError && e.code === "update_running" ? "Une installation est déjà en cours."
        : e instanceof EngineError && e.code === "update_not_offered" ? "Cette version n’est plus proposée : relisez la page."
        : e instanceof EngineError && e.code === "update_unavailable" ? "Les mises à jour sont désactivées sur cette installation."
        : `L’installation n’a pas démarré (${describe(e)}). Rien n’a été modifié.`
      notify({ tone: "bad", text })
      void read()
    } finally {
      setBusy(false)
    }
  }

  const head = <PageHead title="Mises à jour" sub={<>Version installée : <span className="font-mono" data-update-current>{view?.current ?? "…"}</span>.{view?.channel.state === "disabled" && view.channel.reason === "nix_package" ? null : " L’installation redémarre le service ; la page se recharge toute seule."}</>} />
  if (readError && !view) return <div className="flex flex-col gap-4">{head}<ReadError title="Impossible de lire les mises à jour" detail={readError} onRetry={() => void read()} /></div>
  if (!view) return <div className="flex flex-col gap-4">{head}<Loading rows={2} label="Lecture des mises à jour" /></div>

  const offer = view.available ? view.latest : null
  const deferred = offer !== null && later === offer.version
  const enabled = view.channel.state === "enabled"
  return (
    <div className="flex flex-col gap-4" data-section="updates">
      {head}
      <Disabled view={view} />
      {status?.step === "failed" && <Failure status={status} />}
      {status?.stale && (
        <Callout tone="warn" title="Installation arrêtée">
          <span data-section="update-stale">L’installation de {status.version} s’est arrêtée à l’étape « {stepLabel(status.step)} » : son programme d’installation ne tourne plus.
            {" "}Vous pouvez la relancer.</span>
        </Callout>
      )}
      {status?.step === "done" && status.version === view.current && (
        <Banner tone="ok" data-section="update-done" title={`Vous utilisez maintenant ${status.version}.`}>
          {status.updated_at ? `Le service a redémarré le ${dateLabel(status.updated_at)} ; tout est à jour.` : "Tout est à jour."}
        </Banner>
      )}
      {status && running(status) && <Progress status={status} reconnecting={reconnecting} />}
      {status?.step === "done" && status.version !== view.current && <Progress status={status} reconnecting />}
      {enabled && view.error && (
        <Callout tone="warn" title="La vérification a échoué">
          <span data-update-error>{view.error}. Un nouvel essai a lieu plus tard ; rien n’est installé sans vous.</span>
        </Callout>
      )}
      {enabled && !running(status) && offer && !deferred && (
        <section data-section="update-offer" className="flex flex-col gap-3.5 rounded-xl border bg-card p-4">
          <div className="flex flex-wrap items-center gap-2.5">
            <span className="rounded-full bg-tint px-2 text-meta font-medium text-accent-text">Disponible</span>
            <span className="font-heading text-lead font-semibold">Bosco {offer.version}</span>
            <span className="text-meta text-muted-foreground">
              {[offer.published_at ? `publiée le ${dateLabel(offer.published_at)}` : null, offer.size > 0 ? megabytes(offer.size) : null, "signée"].filter(Boolean).join(" · ")}
            </span>
          </div>
          {offer.notes.trim()
            ? <div data-section="update-notes" className="max-h-96 overflow-auto rounded-md border bg-background px-3 py-2"><Markdown text={offer.notes} /></div>
            : <p className="m-0 text-muted-foreground">Cette version ne publie pas de notes.</p>}
          <div className="flex flex-wrap items-center gap-2">
            <Button disabled={busy} data-action="update-install" onClick={() => void install(offer.version)}><ArrowCircleDownIcon aria-hidden />Installer {offer.version}</Button>
            <Button variant="outline" disabled={busy} data-action="update-later" onClick={() => { deferUpdate(offer.version); notify({ tone: "ok", text: `Plus tard : ${offer.version} ne s’affiche plus dans l’en-tête. Elle reste ici.` }) }}>Plus tard</Button>
            <span className="text-meta text-muted-foreground">Les conversations en cours reprennent après le redémarrage (environ 20 s).</span>
          </div>
        </section>
      )}
      {enabled && !running(status) && offer && deferred && (
        <div data-section="update-deferred" className="flex flex-wrap items-center gap-2 rounded-xl border border-dashed px-3.5 py-2.5">
          <ClockIcon aria-hidden className="size-4 text-muted-foreground" />
          <span className="min-w-0 flex-[1_1_16rem]">{offer.version} attend ; rien ne s’installe sans vous.</span>
          <Button size="sm" variant="outline" disabled={busy} onClick={() => void install(offer.version)}>Installer maintenant</Button>
        </div>
      )}
      {enabled && !offer && !view.error && !running(status) && (
        <p className="m-0 text-muted-foreground" data-section="update-current">Vous utilisez la dernière version publiée.</p>
      )}
      {enabled && !running(status) && (
        <div className="flex flex-wrap items-center gap-2 text-meta text-muted-foreground">
          {view.checked_at && <span>Dernière vérification : {dateLabel(view.checked_at)}.</span>}
          <Button size="sm" variant="ghost" data-action="update-refresh" onClick={() => void read(true)}><ArrowClockwiseIcon aria-hidden />Vérifier maintenant</Button>
        </div>
      )}
    </div>
  )
}
