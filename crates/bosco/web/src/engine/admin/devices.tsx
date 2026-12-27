import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { CopyIcon, PlusIcon } from "@phosphor-icons/react"
import { encode } from "uqr"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Callout, Loading, plural } from "../../ui"
import { EngineError } from "../api"
import { NoEffectMeanwhile, useAuthenticationOff } from "../no-authentication"
import {
  cancelPairingLink, createPairingLink, disconnectDevice, disconnectOtherDevices, listDevices, type AdminDevice, type AdminDevices,
} from "../admin-api"
import { Group, Hint, PageHead } from "./parts"
import { describe } from "./shared"
import { momentFr } from "../owner-zone"

/** How often the list is read again while a link is on screen, to show the device it paired. */
const POLL_MS = 5000

/** Whether `origin` names the machine the browser runs on: a link made from it opens nowhere else. */
export function isLoopback(origin: string): boolean {
  const host = new URL(origin).hostname
  return host === "localhost" || host.endsWith(".localhost") || host === "[::1]" || host === "0.0.0.0" || /^127\.\d+\.\d+\.\d+$/.test(host)
}

/** The seconds left, in words. */
function timeLeft(until: number, now: number): string {
  const seconds = Math.max(0, Math.ceil((until - now) / 1000))
  return seconds >= 60 ? `${Math.floor(seconds / 60)} min ${String(seconds % 60).padStart(2, "0")} s` : `${seconds} s`
}

/** `text` as a QR code, drawn here: the link goes to no other service. Always black on white, as cameras expect. */
function QrCode({ text }: { text: string }) {
  const { size, path } = useMemo(() => {
    const { size, data } = encode(text, { ecc: "M", border: 4 })
    return { size, path: data.flatMap((row, y) => row.flatMap((dark, x) => (dark ? [`M${x} ${y}h1v1h-1z`] : []))).join("") }
  }, [text])
  return (
    <svg role="img" aria-label="QR code du lien" viewBox={`0 0 ${size} ${size}`} shapeRendering="crispEdges" className="size-56 max-w-full shrink-0 rounded-lg border">
      <rect width={size} height={size} fill="#fff" />
      <path d={path} fill="#000" />
    </svg>
  )
}

/** A link that is no longer pending may have let someone in: never said to be a success. */
const GONE = "Ce lien n’est plus en attente : il a été utilisé, annulé ou il a expiré. Vérifiez la liste des appareils ci-dessous et déconnectez celui que vous ne reconnaissez pas."

/** The link to cancel was not pending any more. */
class LinkGone extends Error {}

type Shown = { id: string; url: string; until: number }
type Note = { bad: boolean; text: string }

type Props = { onSignedOut: () => void; origin?: string }
const SUB = "Les navigateurs qui ont accès à Bosco."

export function DevicesScreen(props: Props) {
  if (!useAuthenticationOff()) return <Devices {...props} />
  return (
    <NoEffectMeanwhile title="Appareils" sub={SUB}>
      Tous les navigateurs entrent sans lien : en ajouter ou en déconnecter un ne changerait rien. Les appareils déjà connectés sont gardés, et le seront encore quand vous la rétablirez, jusqu’à leur date d’expiration.
    </NoEffectMeanwhile>
  )
}

/**
 * Administration › Appareils: the browsers paired with the assistant. A new link is shown once, here, until it is
 * used, cancelled or expired: its code is only in this component's memory, and is gone when the screen is left.
 */
function Devices({ onSignedOut, origin = location.origin }: Props) {
  const [state, setState] = useState<(AdminDevices & { at: number }) | null>(null)
  const [shown, setShown] = useState<Shown | null>(null)
  const [now, setNow] = useState(() => Date.now())
  const [busy, setBusy] = useState(false)
  const [asked, setAsked] = useState<string | null>(null)
  const [note, setNote] = useState<Note | null>(null)
  const [copied, setCopied] = useState<Note | null>(null)
  const field = useRef<HTMLInputElement>(null)
  const latest = useRef<Shown | null>(null)
  latest.current = shown
  const local = isLoopback(origin)

  /** `before` is what the owner must still read when the list, read after it, fails too. */
  const failed = useCallback((error: unknown, prefix: string, before?: string) => {
    if (error instanceof EngineError && error.status === 401) onSignedOut()
    else setNote({ bad: true, text: `${before ? `${before} ` : ""}${prefix} : ${describe(error)}` })
  }, [onSignedOut])

  const read = useCallback(async (before?: string) => {
    // A list asked for before the link existed does not say that it was used.
    const link = latest.current
    try {
      const next = await listDevices()
      setState({ ...next, at: Date.now() })
      if (link && latest.current?.id === link.id && !next.pending_links.some((pending) => pending.id === link.id)) {
        setShown(null)
        setNote({ bad: false, text: GONE })
      }
    } catch (error) {
      failed(error, "Lecture impossible", before)
    }
  }, [failed])

  useEffect(() => { void read() }, [read])

  const pending = state?.pending_links.length ?? 0
  const ticking = shown !== null || pending > 0
  useEffect(() => {
    if (!ticking) return
    const clock = window.setInterval(() => setNow(Date.now()), 1000)
    return () => window.clearInterval(clock)
  }, [ticking])
  const linkId = shown?.id
  useEffect(() => {
    if (!linkId) return
    const poll = window.setInterval(() => void read(), POLL_MS)
    return () => window.clearInterval(poll)
  }, [linkId, read])
  useEffect(() => {
    if (!shown || now < shown.until) return
    // It may have been used since the last read.
    latest.current = null
    setShown(null)
    setNote({ bad: false, text: GONE })
    void read(GONE)
  }, [shown, now, read])

  const run = async (action: () => Promise<string>) => {
    setBusy(true)
    setNote(null)
    let before: string | undefined
    try {
      const text = await action()
      if (text) setNote({ bad: false, text })
    } catch (error) {
      if (error instanceof EngineError && error.unknown) setNote({ bad: true, text: "Issue inconnue : la réponse s’est perdue. La liste vient d’être relue : vérifiez-la avant de recommencer." })
      else if (error instanceof LinkGone) {
        before = GONE
        setNote({ bad: true, text: GONE })
      } else if (error instanceof EngineError && error.code === "too_many_links") setNote({ bad: true, text: "Déjà seize liens créés en ligne de commande sont en attente. Annulez-en un ou attendez qu’il expire." })
      else if (error instanceof EngineError && error.status === 404) setNote({ bad: false, text: "C’était déjà fait. La liste est à jour." })
      else failed(error, "Rien n’a été fait")
    }
    setAsked(null)
    await read(before)
    setBusy(false)
  }

  const add = () => run(async () => {
    const link = await createPairingLink()
    const at = Date.now()
    const next = { id: link.id, url: `${origin}/#pair=${link.code}`, until: at + link.expires_in_seconds * 1000 }
    latest.current = next
    setNow(at)
    setCopied(null)
    setShown(next)
    return ""
  })

  const cancel = (id: string) => run(async () => {
    const forget = () => {
      if (latest.current?.id !== id) return
      latest.current = null
      setShown(null)
    }
    try {
      await cancelPairingLink(id)
    } catch (error) {
      if (!(error instanceof EngineError && error.status === 404)) throw error
      forget()
      throw new LinkGone()
    }
    forget()
    return "Lien annulé."
  })

  const copy = async () => {
    if (!shown) return
    try {
      await navigator.clipboard.writeText(shown.url)
      setCopied({ bad: false, text: "Lien copié." })
    } catch {
      // Browsers give no clipboard to a page served over plain http from another machine.
      field.current?.select()
      setCopied({ bad: true, text: "Ce navigateur refuse la copie. Le lien est sélectionné : copiez-le à la main." })
    }
  }

  const elsewhere = state?.pending_links.filter((link) => link.id !== shown?.id)
    .map((link) => ({ id: link.id, until: state.at + link.expires_in_seconds * 1000 })).filter((link) => link.until > now) ?? []
  const others = state?.devices.filter((device) => !device.current).length ?? 0

  return (
    <div className="flex flex-col gap-4" data-section="admin-devices">
      <PageHead title="Appareils" sub={SUB}
        action={<Button size="sm" disabled={busy} onClick={() => void add()}><PlusIcon aria-hidden />Ajouter un appareil</Button>} />
      {note && <p role={note.bad ? "alert" : "status"} className={note.bad ? "m-0 text-destructive" : "m-0"}>{note.text}</p>}

      {shown && (
        <Group title="Nouveau lien" help="Il ne sert qu’une fois et n’est affiché qu’ici." data-section="admin-device-link">
          <div className="flex flex-col gap-3 px-4 py-3">
            <Callout tone="warn" title="Ce lien donne un accès complet à Bosco">
              <p className="m-0">Quiconque l’ouvre peut tout lire et tout faire, comme vous. Ne l’envoyez à personne d’autre.</p>
            </Callout>
            {local && (
              <Callout tone="warn" title="Ce lien ne fonctionne que sur cette machine">
                <p className="m-0">
                  Vous naviguez sur <code className="font-mono">{origin}</code>, une adresse que les autres appareils ne peuvent pas joindre.
                  Pour un téléphone, mettez les deux appareils sur un même réseau privé, par exemple Tailscale. Lancez Bosco avec{" "}
                  <code className="font-mono [overflow-wrap:anywhere]">bosco serve --listen ADRESSE_TAILSCALE:8711</code>, ouvrez cette page
                  à cette adresse, puis créez un nouveau lien. N’exposez pas cette adresse sur un réseau public.
                </p>
              </Callout>
            )}
            <div className="flex flex-wrap items-start gap-4">
              {!local && <QrCode text={shown.url} />}
              <div className="flex min-w-0 flex-[1_1_16rem] flex-col gap-2">
                {!local && <p className="m-0">Sur un téléphone, scannez le QR code. Ailleurs, ouvrez le lien dans le navigateur à ajouter.</p>}
                <Input ref={field} readOnly aria-label="Lien d’appairage" value={shown.url} className="font-mono" onFocus={(event: { target: HTMLInputElement }) => event.target.select()} />
                <p role="reminder" className="num m-0 text-meta text-muted-foreground">Expire dans {timeLeft(shown.until, now)}.</p>
                <div className="flex flex-wrap gap-2">
                  <Button size="sm" onClick={() => void copy()}><CopyIcon aria-hidden />Copier le lien</Button>
                  <Button size="sm" variant="outline" disabled={busy} onClick={() => void cancel(shown.id)}>Annuler ce lien</Button>
                </div>
                {copied && <p role="status" className={copied.bad ? "m-0 text-meta text-warn" : "m-0 text-meta"}>{copied.text}</p>}
              </div>
            </div>
          </div>
        </Group>
      )}

      {elsewhere.length > 0 && (
        <Group title="Liens en attente" help="Créés plus tôt ou en ligne de commande, pas encore utilisés.">
          {elsewhere.map((link) => (
            <div key={link.id} data-pending={link.id} className="flex flex-wrap items-center gap-3 px-4 py-3">
              <span className="num min-w-0 flex-1">Expire dans {timeLeft(link.until, now)}</span>
              <Button size="sm" variant="outline" disabled={busy} onClick={() => void cancel(link.id)}>Annuler</Button>
            </div>
          ))}
        </Group>
      )}

      {!state && !note && <Loading rows={3} label="Appareils" />}
      {!state && note?.bad && <div><Button size="sm" onClick={() => { setNote(null); void read() }}>Réessayer</Button></div>}
      {state && (
        <Group title="Appareils connectés">
          {state.devices.map((device) => (
            <DeviceRow key={device.id} device={device} busy={busy} asked={asked === device.id} ask={(on) => setAsked(on ? device.id : null)}
              disconnect={() => void run(async () => { await disconnectDevice(device.id); return "Appareil déconnecté." })} />
          ))}
          {others > 0 && (
            <div className="flex flex-wrap items-center gap-2 px-4 py-3">
              {asked === "others" ? (
                <>
                  <span className="min-w-0 flex-[1_1_16rem]">Seul cet appareil restera connecté. Les liens en attente seront annulés.</span>
                  <Button size="sm" variant="destructive" disabled={busy} onClick={() => void run(async () => {
                    const count = await disconnectOtherDevices()
                    latest.current = null
                    setShown(null)
                    return `${plural(count, "appareil déconnecté", "appareils déconnectés")}. Les liens en attente sont annulés.`
                  })}>Oui, tous les déconnecter</Button>
                  <Button size="sm" variant="ghost" onClick={() => setAsked(null)}>Annuler</Button>
                </>
              ) : <Button size="sm" variant="outline" disabled={busy} onClick={() => setAsked("others")}>Déconnecter tous les autres</Button>}
            </div>
          )}
        </Group>
      )}
      <Hint>
        Le nom vient de ce que le navigateur dit de lui-même : il peut être faux. Pour déconnecter cet appareil, utilisez « Déconnecter ce navigateur » dans le menu.
      </Hint>
    </div>
  )
}

function DeviceRow({ device, busy, asked, ask, disconnect }: { device: AdminDevice; busy: boolean; asked: boolean; ask: (on: boolean) => void; disconnect: () => void }) {
  const name = device.name ?? "Appareil inconnu"
  return (
    <div data-device={device.id} className="flex flex-wrap items-center gap-x-3 gap-y-2 px-4 py-3">
      <div className="min-w-0 flex-[1_1_16rem]">
        <p className="m-0 flex flex-wrap items-center gap-2">
          <b className="font-medium">{name}</b>
          {device.current && <span className="rounded-full bg-tint px-2 text-meta text-info">Cet appareil</span>}
        </p>
        <p className="m-0 text-meta text-muted-foreground [overflow-wrap:anywhere]">
          {device.opened_with === "password" ? "Connecté avec le mot de passe" : device.opened_with === "oidc" ? "Connecté par le fournisseur d’identité" : "Appairé"} le {momentFr(device.paired_at)}{device.opened_from && ` depuis ${device.opened_from}`}.{" "}
          {device.last_used_at ? `Dernière utilisation : ${momentFr(device.last_used_at)}, à quelques minutes près${device.last_from ? `, depuis ${device.last_from}` : ""}.` : "Dernière utilisation inconnue."}{" "}
          Expire le {momentFr(device.expires_at)}.
        </p>
      </div>
      {!device.current && (asked ? (
        <div className="flex flex-wrap items-center gap-2">
          <Button size="sm" variant="destructive" disabled={busy} onClick={disconnect}>Oui, déconnecter</Button>
          <Button size="sm" variant="ghost" onClick={() => ask(false)}>Annuler</Button>
        </div>
      ) : <Button size="sm" variant="outline" disabled={busy} aria-label={`Déconnecter ${name}`} onClick={() => ask(true)}>Déconnecter</Button>)}
    </div>
  )
}
