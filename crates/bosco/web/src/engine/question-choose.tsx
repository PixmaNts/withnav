import { DisplayView, SiteLink } from "../display/display"
import type { Item, ListBlock } from "../display/read"
import { exactWords, visible } from "../display/values"
import { Observed } from "../ui"
import { Button } from "@/components/ui/button"
import type { QuestionChoice, RunQuestion } from "./api"

/** The list an `ask` step has the owner pick from, as frozen with its question; null for a question with options. */
export function listOf(question: RunQuestion): Item[] | null {
  const request = question.request as { choose?: unknown } | null | undefined
  if (question.subject.kind !== "step" || !request?.choose) return null
  const last = question.display?.blocks.at(-1)
  return last?.type === "list" && last.items.length === question.options.length ? (last as ListBlock).items : null
}

/**
 * The items, each drawn as outside data with its own button. They come from the run and may quote a
 * stranger, so nothing in them is a picture, and the one link is the item's page, by its address.
 */
export function ChooseList({ question, items, sending, onAnswer }: { question: RunQuestion; items: Item[]; sending: boolean; onAnswer: (choice: QuestionChoice) => void }) {
  return (
    <Observed block label="Données de l’exécution">
      <ol role="list" className="m-0 flex list-none flex-col divide-y p-0">
        {items.map((item, i) => {
          const number = question.options[i]
          return (
            <li key={number} data-choose-item={number} className="flex flex-wrap items-start gap-x-3 gap-y-1 py-2">
              <span className="num flex size-5 shrink-0 items-center justify-center rounded-full bg-tint text-meta font-semibold text-accent-text">{number}</span>
              <div className="min-w-0 flex-1 basis-48">
                <DisplayView literal display={{ title: "", summary: "", blocks: [{ type: "list", numbered: false, exact: true, items: [{ ...item, url: undefined }] }] }} />
                {item.url && <SiteLink whole url={item.url} title={visible(item.title)} />}
              </div>
              <Button size="sm" variant="outline" className="ml-8 pointer-coarse:min-h-11" disabled={sending}
                aria-label={`Choisir le ${number} : ${visible(exactWords(item.title))}`} onClick={() => onAnswer(number)}>Choisir</Button>
            </li>
          )
        })}
      </ol>
    </Observed>
  )
}
