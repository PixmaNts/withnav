import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode, type RefObject } from "react"
import { ConfirmDialog, HttpError, ImageView, MAX_IMAGE_BYTES, isRasterImage, type AttachmentLabels, type ComposerHandle, type ModelEntry, type ShownImage } from "@withnav/chat"
import { folderUse, getDefinition, removeStoredFile, type DefinitionView, type FolderUse, type PersonaTools, type StoredFile } from "./conversation-client"
import { otherReaders, readsAsGiven, readsAsIs } from "./file-reading"
import { looksLikeImage, redraw, type Redrawn } from "./image-reduce"
import { nameOf } from "./persona"

/** 1 000 octets to the kilo-octet, as file managers show sizes. */
const sizeFr = (bytes: number) =>
  bytes < 1000 ? `${bytes} o` : bytes < 1_000_000 ? `${Math.ceil(bytes / 1000)} ko` : `${(bytes / 1_000_000).toLocaleString("fr-FR", { maximumFractionDigits: 1 })} Mo`

/** The chat's words around images and files. */
export const ATTACHMENTS_FR: AttachmentLabels = {
  attachImages: "Joindre des images",
  attachImagesHint: "Joindre des images (ou les coller, ou les déposer dans le message)",
  attachFiles: "Joindre des fichiers",
  takePhoto: "Prendre une photo",
  pending: "Pièces jointes à envoyer",
  remove: (name) => `Retirer ${name}`,
  imageTooLarge: (names) => `${names} : image de plus de 3,9 Mo, non jointe.`,
  fileTooLarge: (names) => `${names} : fichier de plus de 20 Mo, non joint.`,
  emptyFile: (names) => `${names} : fichier vide, non joint.`,
  tooMany: (max) => `Un message porte au plus ${max} pièces jointes.`,
  textOnly: "Cette conversation n’accepte que du texte.",
  notWithCommand: "Les pièces jointes partent avec un message, pas avec une commande.",
  size: sizeFr,
  openImage: (label) => `${label} : voir en grand`,
  unavailable: "indisponible",
  fullSize: (label) => label,
  newTab: "Ouvrir dans un nouvel onglet",
  gone: "Cette image n’est plus disponible.",
}

/** The persona's definition, read once `needed`: `undefined` meanwhile, `null` when it cannot be. */
function useDefinition(persona: string, needed: boolean, onUnauthorized: () => void): DefinitionView | null | undefined {
  const [definition, setDefinition] = useState<DefinitionView | null | undefined>(undefined)
  useEffect(() => {
    if (!needed) return
    let live = true
    getDefinition(persona, onUnauthorized).then((d) => { if (live) setDefinition(d) }, () => { if (live) setDefinition(null) })
    return () => { live = false }
  }, [persona, needed, onUnauthorized])
  return definition
}

/** What the attached files already take in the persona's folder, read each time a first file is attached. */
function useFolderUse(persona: string, needed: boolean, onUnauthorized: () => void): FolderUse | null {
  const [use, setUse] = useState<FolderUse | null>(null)
  useEffect(() => {
    if (!needed) return
    let live = true
    folderUse(persona, onUnauthorized).then((u) => { if (live) setUse(u) }, () => { if (live) setUse(null) })
    return () => { live = false }
  }, [persona, needed, onUnauthorized])
  return needed ? use : null
}

/**
 * The files among `files` that nothing here is known to read, once their first bytes were looked at: `read` would show
 * gibberish, and the extension tools, when the persona has them (`given`), take no such file either.
 */
function useUnreadable(files: File[], given: boolean): File[] {
  const [seen, setSeen] = useState(() => new Map<File, { read: boolean; given: boolean }>())
  useEffect(() => {
    let live = true
    for (const file of files) {
      if (seen.has(file)) continue
      void Promise.all([readsAsIs(file), readsAsGiven(file)]).then(([plain, asGiven]) => { if (live) setSeen((all) => new Map(all).set(file, { read: plain !== false, given: asGiven })) })
    }
    return () => { live = false }
  }, [files, seen])
  return files.filter((f) => { const how = seen.get(f); return how && !how.read && !(given && how.given) })
}

/** What redrawing did to each image this page made. */
const redrawn = new WeakMap<File, Redrawn>()

/** An image this browser could not read or bring under the limit, and the draft it was chosen for. */
type Unread = { file: File; draft: string }

/** The images being redrawn and those set aside, by draft: of the page, as the drafts they belong to are. */
type Preparing = { working: Record<string, number>; unread: Unread[] }
let preparing: Preparing = { working: {}, unread: [] }
const watching = new Set<() => void>()
function prepared(next: (now: Preparing) => Preparing) {
  preparing = next(preparing)
  watching.forEach((l) => l())
}
const watch = (l: () => void) => { watching.add(l); return () => { watching.delete(l) } }
const count = (draft: string, by: number) => prepared((p) => ({ ...p, working: { ...p.working, [draft]: (p.working[draft] ?? 0) + by } }))

async function prepare(files: File[], draft: string): Promise<File[]> {
  const heavy = files.filter((f) => f.size > 0 && looksLikeImage(f) && (!isRasterImage(f) || f.size > MAX_IMAGE_BYTES))
  if (heavy.length === 0) return files
  count(draft, 1)
  const ready: File[] = []
  // One at a time: each holds a whole decoded photo.
  for (const file of files) {
    if (!heavy.includes(file)) { ready.push(file); continue }
    const made = await redraw(file, MAX_IMAGE_BYTES)
    if (made) { redrawn.set(made.file, made.how); ready.push(made.file) } else prepared((p) => ({ ...p, unread: [...p.unread, { file, draft }] }))
  }
  count(draft, -1)
  return ready
}
const settle = (file: File) => prepared((p) => ({ ...p, unread: p.unread.filter((u) => u.file !== file) }))

/**
 * The images just chosen, made fit to send: one under the limit is left untouched, a heavier one or one in a format no
 * model takes is redrawn, and one this browser cannot read is set aside for the owner to decide.
 */
export function usePreparedImages() {
  const now = useSyncExternalStore(watch, () => preparing)
  return { ...now, prepare, settle }
}

type Stored = StoredFile & { persona: string; problem?: string }

/** The files stored for messages that did not go, kept with the drafts: of the page, whichever chat shows them. */
let left: Stored[] = []
let reached: StoredFile[] = []
const waiting = new Set<() => void>()
function listed(next: (now: Stored[]) => Stored[]) {
  left = next(left)
  waiting.forEach((l) => l())
}
const watchStored = (l: () => void) => { waiting.add(l); return () => { waiting.delete(l) } }
const onStored = (file: StoredFile) => { reached.push(file) }

/**
 * The files stored for messages that did not go. `onStored` hears of each file as it reaches the folder; `sent` says
 * how the message that carried some ended: the ones it named are forgotten, the others stay listed until the owner
 * deletes or keeps them.
 */
export function useStoredFiles(persona: string, composer: RefObject<ComposerHandle | null>, onUnauthorized: () => void) {
  const all = useSyncExternalStore(watchStored, () => left)
  const stored = useMemo(() => all.filter((s) => s.persona === persona), [all, persona])
  const sent = useCallback((files: File[], ok: boolean) => {
    const mine = reached.filter((s) => files.includes(s.file)).map((s) => ({ ...s, persona }))
    reached = reached.filter((s) => !files.includes(s.file))
    listed((now) => (ok ? now.filter((s) => !files.includes(s.file)) : [...now, ...mine]))
  }, [persona])
  const forget = useCallback((gone: (s: StoredFile) => boolean) => listed((now) => now.filter((s) => s.persona !== persona || !gone(s))), [persona])
  const remove = useCallback(async (of: Stored) => {
    try {
      await removeStoredFile(persona, of, onUnauthorized)
      composer.current?.detach(of.file)
      forget((s) => s.path === of.path)
    } catch (e) {
      const code = e instanceof HttpError ? e.reason : undefined
      const problem = code === "file_in_message" ? "Il reste dans le dossier : un message le nomme déjà."
        : code === "file_changed" ? "Il reste dans le dossier : il a été modifié depuis."
        : code === "not_found" ? "Bosco ne peut plus le supprimer lui-même, sans doute parce qu’il a redémarré : supprimez-le dans le dossier si vous n’en voulez pas."
        : `Il n’a pas été supprimé : ${e instanceof Error ? e.message : String(e)}`
      listed((now) => now.map((s) => (s.persona === persona && s.path === of.path ? { ...s, problem } : s)))
    }
  }, [persona, composer, forget, onUnauthorized])
  return { stored, onStored, sent, forget, remove }
}

/**
 * What the owner should know about what the draft carries, above the message. Send is held back (`blocked`) while an
 * image is being redrawn, and for what could not work at all: a model that does not declare images would be given a
 * mention in place of the picture, and a persona without `read` could never open a file.
 */
export function useAttachmentNotice({ persona, conversation, draft, files, model, models, tools, images: prepared, stored: kept, composer, onChooseModel, onUnauthorized }: {
  persona: string; conversation: string | null; draft: string; files: File[]; model: string | null; models: ModelEntry[]; tools: PersonaTools | null
  images: ReturnType<typeof usePreparedImages>; stored: ReturnType<typeof useStoredFiles>; composer: RefObject<ComposerHandle | null>
  onChooseModel: () => void; onUnauthorized: () => void
}): { notice: ReactNode; blocked: boolean } {
  const images = files.filter(isRasterImage)
  const documents = files.filter((f) => !isRasterImage(f))
  const canRead = !tools || tools.tools.some((t) => t.name === "read")
  const extensions = tools?.tools.some((t) => t.name === "extension_look") === true
  const unreadable = useUnreadable(files, extensions).filter((f) => documents.includes(f))
  const definition = useDefinition(persona, (images.length > 0 && !model) || unreadable.length > 0, onUnauthorized)
  const use = useFolderUse(persona, documents.length > 0 && canRead, onUnauthorized)
  const own = definition === undefined ? undefined : definition?.model?.effective ?? null
  const used = model ?? own
  const notices: ReactNode[] = []
  let blocked = false

  if ((prepared.working[draft] ?? 0) > 0) {
    blocked = true
    notices.push(<div key="working" role="status" className="attach-note"><p>Réduction de l’image en cours…</p></div>)
  }
  for (const { file } of prepared.unread.filter((u) => u.draft === draft)) {
    const format = /hei[cf]/i.test(file.type) || /\.hei[cf]$/i.test(file.name) ? "une photo HEIC, un format que votre navigateur ne sait pas lire" : "une image que votre navigateur ne sait pas lire ou réduire"
    notices.push(
      <div key={`unread:${file.name}`} role="group" aria-label={`${file.name}, illisible ici`} className="attach-notice">
        <p>{file.name} est {format} : elle ne peut pas être montrée au modèle. Vous pouvez l’enregistrer en JPEG ou en PNG et la joindre à nouveau, ou la joindre telle quelle comme fichier.</p>
        <button type="button" className="btn" onClick={() => {
          prepared.settle(file)
          // Under a type that is no image's, it goes to the persona's folder whatever its name.
          composer.current?.attach([new File([file], file.name, { type: "application/octet-stream", lastModified: file.lastModified })])
        }}>Joindre comme fichier</button>
        <button type="button" className="btn ghost" onClick={() => prepared.settle(file)}>Ne pas joindre</button>
      </div>,
    )
  }

  if (images.length > 0 && used === undefined) blocked = true
  else if (images.length > 0 && models.find((m) => m.name === used)?.images !== true) {
    blocked = true
    const able = models.filter((m) => m.images === true).map((m) => m.name)
    notices.push(
      <div key="images" role="alert" className="attach-notice">
        <p>
          {used ? <>Le modèle <code>{used}</code> ne déclare pas lire les images</> : <>On ne sait pas si le modèle de cette conversation lit les images</>} : retirez-les, ou choisissez un modèle qui les lit.{" "}
          {able.length > 0
            ? <>Le catalogue en compte {able.length} : {able.slice(0, 3).map((name, i) => <span key={name}>{i > 0 && ", "}<code>{name}</code></span>)}{able.length > 3 && "…"}</>
            : <>Aucun modèle du catalogue ne le déclare : cela se règle dans <a href="#administration">Administration</a>.</>}
        </p>
        <button type="button" className="btn" onClick={onChooseModel}>Choisir un modèle</button>
      </div>,
    )
  }
  if (images.length > 0) {
    const untouched = images.some((f) => !redrawn.has(f))
    notices.push(
      <div key="sizes" role="status" aria-label="Images à envoyer" className="attach-note">
        {images.map((f, i) => {
          const how = redrawn.get(f)
          return how && (
            <p key={`${f.name}:${i}`}>
              {f.name} : image {f.size < how.from ? "réduite" : "convertie"} de {sizeFr(how.from)} à {sizeFr(f.size)}, sans ses métadonnées (lieu, date, appareil).
              {how.lostTransparency && " Sa transparence n’a pas pu être gardée."}{how.mayLoseMotion && " Si elle était animée, seule une image en est gardée."}
            </p>
          )
        })}
        {untouched && <p>Une image envoyée telle quelle garde ses métadonnées, dont le lieu de la prise de vue si l’appareil l’a noté.</p>}
      </div>,
    )
  }

  if (documents.length > 0 && !canRead) {
    blocked = true
    notices.push(
      <div key="files" role="alert" className="attach-notice">
        <p>{nameOf(persona)} n’a pas le droit de lire des fichiers : retirez-les, ou <a href={`#personas/${encodeURIComponent(persona)}/outils`}>modifiez ses droits</a>.</p>
      </div>,
    )
  } else if (tools && unreadable.length > 0) {
    const other = otherReaders(tools, definition === undefined ? undefined : definition?.access ?? null)
    if (other) notices.push(
      <div key="reading" role="status" aria-label="Lecture du fichier" className="attach-note">
        <p>
          {unreadable.map((f) => f.name).join(", ")} : ce n’est pas du texte simple, l’outil <code>read</code> n’en montrera rien de lisible.{" "}
          {other.shell
            ? <>Avec <code>bash</code>, ce persona peut essayer de l’ouvrir avec les programmes installés sur la machine de Bosco ; cette page ne sait pas lesquels le sont.</>
            : <>Ce persona n’a pas d’outil connu pour lire ce type de fichier.</>}
          {other.servers.length > 0 && <> Il a aussi accès à {other.servers.length > 1 ? "des serveurs MCP" : "un serveur MCP"} ({other.servers.join(", ")}) : cette page ne sait pas si l’un d’eux lit ce fichier.</>}
          {extensions && <> Pour qu’une extension le lise, il faut un outil qui le lise, accordé à {nameOf(persona)}.</>}
        </p>
      </div>,
    )
  }
  if (use) notices.push(
    <div key="use" className="attach-note">
      <p>{use.files === 0 && use.complete ? "Aucun fichier joint n’est encore gardé" : `Fichiers joints déjà gardés : ${use.complete ? "" : "au moins "}${use.files}, soit ${sizeFr(use.bytes)}`} dans <code>{use.folder}/</code> du dossier de {nameOf(persona)}.</p>
    </div>,
  )

  for (const s of kept.stored.filter((s) => s.conversation === conversation)) {
    const attached = files.includes(s.file)
    notices.push(
      <div key={`stored:${s.path}`} role="group" aria-label={`${s.file.name}, déjà enregistré`} className="attach-notice">
        <p>
          {s.problem ? <>{s.file.name} (<code>{s.path}</code>). {s.problem}</>
            : attached ? <>{s.file.name} est déjà enregistré dans le dossier de {nameOf(persona)}, sous <code>{s.path}</code> : renvoyez le message, il ne sera pas transmis une seconde fois.</>
            : <>{s.file.name} n’est plus dans le message mais reste dans le dossier de {nameOf(persona)}, sous <code>{s.path}</code>.</>}
        </p>
        {!s.problem && <button type="button" className="btn" onClick={() => void kept.remove(s)}>Supprimer du dossier</button>}
        {(s.problem || !attached) && <button type="button" className="btn ghost" onClick={() => kept.forget((x) => x.path === s.path)}>{s.problem ? "Fermer" : "Le garder"}</button>}
      </div>,
    )
  }
  return { notice: notices.length ? <div className="attach-notices">{notices}</div> : null, blocked }
}

/**
 * The question before a file is written in a folder that is not the assistant's own: `ask` resolves to the owner's
 * answer, and `question` is the dialog to show meanwhile. It belongs to the conversation the file is for: opening
 * another one answers no.
 */
export function useFolderQuestion(persona: string, shown: string | null): { ask: (folder: string, conversation: string) => Promise<boolean>; question: ReactNode } {
  const [asked, setAsked] = useState<{ folder: string; conversation: string } | null>(null)
  const answer = useRef<((yes: boolean) => void) | null>(null)
  const settle = useCallback((yes: boolean) => {
    answer.current?.(yes)
    answer.current = null
    setAsked(null)
  }, [])
  useEffect(() => () => answer.current?.(false), [])
  const elsewhere = asked !== null && asked.conversation !== shown
  useEffect(() => { if (elsewhere) settle(false) }, [elsewhere, settle])
  const ask = useCallback((folder: string, conversation: string) => new Promise<boolean>((resolve) => {
    answer.current?.(false)
    answer.current = resolve
    setAsked({ folder, conversation })
  }), [])
  // As a destructive choice, focus starts on « Annuler »: the Enter that sent the message must not answer too.
  const question = asked === null || elsewhere ? null : (
    <ConfirmDialog title="Écrire dans votre dossier ?" icon={null} danger error={null} busy={false} confirmLabel="Écrire dans ce dossier" cancelLabel="Annuler"
      onConfirm={() => settle(true)} onDismiss={() => settle(false)}>
      <div>
        {nameOf(persona)} travaille dans <code>{asked.folder}</code>, un dossier que vous avez choisi hors de ceux de Bosco. Vos fichiers y seront
        enregistrés sous <code>pieces-jointes/</code>, sans rien remplacer. La question n’est posée qu’une fois par conversation.
      </div>
    </ConfirmDialog>
  )
  return { ask, question }
}

/** One image of the conversation, as large as the thread allows. */
export function ImageDialog({ shown, onClose }: { shown: ShownImage; onClose: () => void }) {
  const close = useRef<HTMLButtonElement>(null)
  useEffect(() => close.current?.focus(), [])
  return (
    <div className="backdrop" onMouseDown={onClose}>
      <div className="image-dialog" role="dialog" aria-modal="true" aria-label={shown.image.name || "Image"}
        onMouseDown={(e) => e.stopPropagation()} onKeyDown={(e) => { if (e.key === "Escape") { e.preventDefault(); onClose() } }}>
        <button ref={close} type="button" className="btn" onClick={onClose}>Fermer</button>
        <ImageView shown={shown} />
      </div>
    </div>
  )
}

/** The question before a conversation is read by another model than the persona's only one. */
export function useReaderQuestion(): { ask: (words: string) => Promise<boolean>; question: ReactNode } {
  const [asked, setAsked] = useState<string | null>(null)
  const answer = useRef<((yes: boolean) => void) | null>(null)
  const settle = useCallback((yes: boolean) => {
    answer.current?.(yes)
    answer.current = null
    setAsked(null)
  }, [])
  useEffect(() => () => answer.current?.(false), [])
  const ask = useCallback((words: string) => new Promise<boolean>((resolve) => {
    answer.current?.(false)
    answer.current = resolve
    setAsked(words)
  }), [])
  const question = asked === null ? null : (
    <ConfirmDialog title="Faire lire cette conversation par un autre modèle ?" icon={null} danger error={null} busy={false} confirmLabel="Changer de modèle" cancelLabel="Annuler"
      onConfirm={() => settle(true)} onDismiss={() => settle(false)}>
      <div>{asked}</div>
    </ConfirmDialog>
  )
  return { ask, question }
}
