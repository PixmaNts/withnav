import { DisplayView, SiteLink } from "../display/display"
import type { Item, ListBlock } from "../display/read"
import { exactWords, visible } from "../display/values"
import { Observed } from "../ui"
import { Button } from "@/components/ui/button"
import type { CardChoice, EngineCard } from "./api"

/** The list an `ask` step has the owner pick from, as frozen with its card; null for a question with options. */
export function listOf(card: EngineCard): Item[] | null {
  const request = card.request as { choose?: unknown } | null | undefined
  if (card.subject.kind !== "step" || !request?.choose) return null
  const last = card.display?.blocks.at(-1)
  return last?.type === "list" && last.items.length === card.options.length ? (last as ListBlock).items : null
}

const titleOf = (card: EngineCard, number: string | undefined) => visible(exactWords(listOf(card)?.[Number(number) - 1]?.title ?? ""))

/** What became of the question: the item taken is still named once the card is answered. */
export function chosenWords(card: EngineCard): string | null {
  if (card.state === "refused") return "Aucun choisi."
  return card.state === "approved" && card.answer ? `Choisi : le ${card.answer}, « ${titleOf(card, card.answer)} ».` : null
}

/** What an answer did, said after the owner's press. */
export const answeredWords = (card: EngineCard, answer: string | undefined) =>
  answer === undefined ? "Aucun choisi : l’exécution reprend." : `« ${titleOf(card, answer)} » choisi : l’exécution reprend.`

/**
 * The items, each drawn as outside data with its own button. They come from the run and may quote a
 * stranger, so nothing in them is a picture, and the one link is the item's page, by its address.
 */
export function ChooseList({ card, items, sending, onAnswer }: { card: EngineCard; items: Item[]; sending: boolean; onAnswer: (choice: CardChoice) => void }) {
  return (
    <Observed block label="Données de l’exécution">
      <ol role="list" className="m-0 flex list-none flex-col divide-y p-0">
        {items.map((item, i) => {
          const number = card.options[i]
          const taken = card.answer === number
          return (
            <li key={number} data-choose-item={number} aria-current={taken || undefined} className="flex flex-wrap items-start gap-x-3 gap-y-1 py-2">
              <span className="num flex size-5 shrink-0 items-center justify-center rounded-full bg-tint text-meta font-semibold text-accent-text">{number}</span>
              <div className="min-w-0 flex-1 basis-48">
                <DisplayView literal display={{ title: "", summary: "", blocks: [{ type: "list", numbered: false, exact: true, items: [{ ...item, url: undefined }] }] }} />
                {item.url && <SiteLink whole url={item.url} title={visible(item.title)} />}
              </div>
              {card.state === "pending" && (
                <Button size="sm" variant="outline" className="ml-8 pointer-coarse:min-h-11" disabled={sending}
                  aria-label={`Choisir le ${number} : ${visible(exactWords(item.title))}`} onClick={() => onAnswer(number)}>Choisir</Button>
              )}
              {taken && <span className="text-meta font-semibold">Choisi</span>}
            </li>
          )
        })}
      </ol>
    </Observed>
  )
}
