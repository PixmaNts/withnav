import { useCallback, useEffect, useRef, useState, type ReactNode } from "react"
import { ConfirmDialog, ImageView, isRasterImage, type AttachmentLabels, type ModelEntry, type ShownImage } from "@withnav/chat"
import { getDefinition, type PersonaTools } from "./conversation-client"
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

/**
 * The model a new conversation gets while the owner picks none: the persona's own. `undefined` while it is read,
 * `null` when it is not known. Read only once `needed`.
 */
function useOwnModel(persona: string, needed: boolean, onUnauthorized: () => void): string | null | undefined {
  const [model, setModel] = useState<string | null | undefined>(undefined)
  useEffect(() => {
    if (!needed) return
    let live = true
    getDefinition(persona, onUnauthorized).then(
      (d) => { if (live) setModel(d.model?.effective ?? null) },
      () => { if (live) setModel(null) },
    )
    return () => { live = false }
  }, [persona, needed, onUnauthorized])
  return model
}

/**
 * Why what the owner attached cannot go, said above the message before anything is sent: a model that does not
 * declare images would be given a mention in place of the picture, and a persona without `read` could never open a
 * file. `blocked` holds Send back meanwhile.
 */
export function useAttachmentNotice({ persona, files, model, models, tools, onChooseModel, onUnauthorized }: {
  persona: string; files: File[]; model: string | null; models: ModelEntry[]; tools: PersonaTools | null; onChooseModel: () => void; onUnauthorized: () => void
}): { notice: ReactNode; blocked: boolean } {
  const images = files.some(isRasterImage)
  const documents = files.some((f) => !isRasterImage(f))
  const own = useOwnModel(persona, images && !model, onUnauthorized)
  const used = model ?? own
  const notices: ReactNode[] = []
  let blocked = false
  if (images && used === undefined) blocked = true
  else if (images && models.find((m) => m.name === used)?.images !== true) {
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
  if (documents && tools && !tools.tools.some((t) => t.name === "read")) {
    blocked = true
    notices.push(
      <div key="files" role="alert" className="attach-notice">
        <p>{nameOf(persona)} n’a pas le droit de lire des fichiers : retirez-les, ou <a href={`#personas/${encodeURIComponent(persona)}/outils`}>modifiez ses droits</a>.</p>
      </div>,
    )
  }
  return { notice: notices.length ? notices : null, blocked }
}

/**
 * The question before a file is written in a folder that is not the assistant's own: `ask` resolves to the owner's
 * answer, and `question` is the dialog to show meanwhile. Leaving the conversation answers no.
 */
export function useFolderQuestion(persona: string): { ask: (folder: string) => Promise<boolean>; question: ReactNode } {
  const [folder, setFolder] = useState<string | null>(null)
  const answer = useRef<((yes: boolean) => void) | null>(null)
  const settle = useCallback((yes: boolean) => {
    answer.current?.(yes)
    answer.current = null
    setFolder(null)
  }, [])
  useEffect(() => () => answer.current?.(false), [])
  const ask = useCallback((asked: string) => new Promise<boolean>((resolve) => {
    answer.current?.(false)
    answer.current = resolve
    setFolder(asked)
  }), [])
  // As a destructive choice, focus starts on « Annuler »: the Enter that sent the message must not answer too.
  const question = folder === null ? null : (
    <ConfirmDialog title="Écrire dans votre dossier ?" icon={null} danger error={null} busy={false} confirmLabel="Écrire dans ce dossier" cancelLabel="Annuler"
      onConfirm={() => settle(true)} onDismiss={() => settle(false)}>
      <div>
        {nameOf(persona)} travaille dans <code>{folder}</code>, un dossier que vous avez choisi hors de ceux de l’assistant. Vos fichiers y seront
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
