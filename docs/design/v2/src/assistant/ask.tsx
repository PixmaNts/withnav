import { useEffect, useRef, useState } from "react"
import { PaperPlaneRightIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Textarea } from "@/components/ui/textarea"
import { Message, MessageContent, MessageGroup } from "@/components/ui/message"
import { Bubble, BubbleContent } from "@/components/ui/bubble"
import { useShell } from "@/shell/shell"
import { WhoName } from "./bits"
import { useStore } from "./store"

type Turn = { me: boolean; text: string; links?: { id: string; label: string }[] }

// A conversation is not a task. If something needs doing, the Coordinator makes a work item and says so.
export function Ask() {
  const { v, openItem } = useStore()
  const { setTasks } = useShell()
  const [turns, setTurns] = useState<Turn[]>([])
  const [text, setText] = useState("")
  const end = useRef<HTMLDivElement>(null)
  useEffect(() => setTasks([{ label: "Ask what is left this week", note: "Ordinary: the agent types and sends.", steps: [{ ref: "Message to the Coordinator", action: "setValue", args: ["What’s left for me this week?"] }, { ref: "Send", action: "press" }] }]), [setTasks])
  useEffect(() => { end.current?.scrollIntoView({ block: "end" }) }, [turns])
  const send = (q: string) => {
    if (!q.trim()) return
    const open = v.needs.filter((n) => n.open)
    const reply: Turn = /left|reste|week|semaine/i.test(q)
      ? { me: false, text: open.length ? `${open.length === 1 ? "One thing" : `${open.length} things`} for you. Everything else is with the team:` : "Nothing for you. The team has the rest.", links: open.map((n) => ({ id: n.item, label: n.title })) }
      : { me: false, text: "I’ve noted it. If it needs doing, I’ll make it a work item, tell you who owns it, and it will show on Today." }
    setTurns((t) => [...t, { me: true, text: q }, reply]); setText("")
  }
  return (
    <div className="mx-auto flex h-full w-full max-w-3xl min-h-0 flex-col p-4 @3xl:p-8">
      <header className="mb-4">
        <h1 className="font-heading text-2xl font-semibold tracking-tight">Ask</h1>
        <p className="text-muted-foreground">Talk to the <WhoName who="coord" />. Same conversation as Telegram › General.</p>
      </header>
      <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-auto rounded-xl border bg-card p-4">
        {turns.length === 0 && (
          <div className="m-auto flex max-w-sm flex-col items-center gap-3 text-center text-muted-foreground">
            <p>Ask about anything the team carries, or hand something over.</p>
            <div className="flex flex-wrap justify-center gap-2">
              {["What’s left for me this week?", "Renew the car insurance quote"].map((q) => <Button key={q} size="sm" variant="outline" onClick={() => send(q)}>{q}</Button>)}
            </div>
          </div>
        )}
        <MessageGroup>
          {turns.map((t, i) => (
            <Message key={i} align={t.me ? "end" : "start"}>
              <MessageContent>
                <Bubble variant={t.me ? "default" : "muted"}>
                  <BubbleContent>
                    {t.text}
                    {t.links && t.links.length > 0 && (
                      <ul className="mt-1 flex flex-col gap-0.5">
                        {t.links.map((l) => <li key={l.id}><button type="button" className="text-left underline underline-offset-4" onClick={() => openItem(l.id)}>{l.label}</button></li>)}
                      </ul>
                    )}
                  </BubbleContent>
                </Bubble>
              </MessageContent>
            </Message>
          ))}
        </MessageGroup>
        <div ref={end} />
      </div>
      <form className="mt-3 flex items-end gap-2" onSubmit={(e) => { e.preventDefault(); send(text) }}>
        <Textarea aria-label="Message to the Coordinator" value={text} onChange={(e) => setText(e.target.value)} rows={1} placeholder="Message the Coordinator" className="min-h-10 flex-1 resize-none"
          onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); send(text) } }} />
        <Button type="submit" aria-label="Send" className="pressable"><PaperPlaneRightIcon /></Button>
      </form>
    </div>
  )
}
