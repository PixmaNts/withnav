import { useEffect, useState, type ReactNode } from "react"
import { ArrowUpIcon, TreeStructureIcon, TargetIcon, CaretRightIcon, CheckIcon, PaperPlaneRightIcon, UsersThreeIcon, CompassIcon, DiamondIcon, BookmarkSimpleIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Textarea } from "@/components/ui/textarea"
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover"
import { Trace, TraceDescription, TraceIcon, TraceLine, TraceTitle } from "@/components/ui/trace"
import { Spinner } from "@/components/ui/spinner"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import { Seg } from "@/components/seg"
import { cn } from "@/lib/utils"
import { useShell } from "@/shell/shell"
import { CrewName, Mono } from "./bits"
import { AGENTS } from "./data"
import { PermissionCard, type Call } from "./perm"
import { ModelPicker } from "./picker"
import { useNav } from "./store"

const CALLS: Record<string, Call> = {
  edit: { id: "edit", tool: "write", agent: "build", title: "Write", path: "src/parser/incr.rs", lines: [{ kind: "add", text: "+ pub struct IncrParser { buf: String, pos: usize }" }, { kind: "add", text: "+ impl IncrParser {" }, { kind: "add", text: "+     pub fn feed(&mut self, chunk: &str) -> Vec<Event> {" }, { kind: "add", text: "+         self.buf.push_str(chunk); self.drain()" }, { kind: "add", text: "+     }" }, { kind: "add", text: "+ }" }], always: "Always for src/parser",
    review: { conclusion: "A new file inside the project, the one the Captain asked for.", basis: "“swap the toml parser for an incremental one”", consequence: "adds src/parser/incr.rs; nothing else changes.", at: "14:06" } },
  rm: { id: "rm", tool: "bash", agent: "build", title: "Run", compound: [{ cmd: "rm -rf ~/.cache/omniroute/models", note: "deletes 3 files outside the project, in another tool’s cache", hot: true }, { cmd: "&&", note: "" }, { cmd: "cargo clean", note: "removes target/ in this project" }],
    consequence: "deletes 3 files outside the project, then the build cache.", always: undefined,
    review: { conclusion: "Deletes files in another tool’s cache directory; the Captain asked to fix the failing build, not to remove OmniRoute’s model cache.", basis: "“the build fails after the model rename, fix it”", consequence: "OmniRoute downloads its catalogue again on next start.", at: "14:52" } },
  gh: { id: "gh", tool: "bash", agent: "build", title: "Run", compound: [{ cmd: "gh pr comment 412 --body-file review.md", note: "publishes a comment on GitHub, visible to everyone on the repository", hot: true }],
    consequence: "publishes a comment on GitHub.", always: "Always for gh pr comment",
    review: { conclusion: "Publishing is outside the workspace and can’t be taken back; the Captain asked for the review to be posted, but not in this session’s last turns.", basis: "“post the review on PR 412 once you’re done” (31 turns ago)", consequence: "a public comment on PixmaNts/omniroute#412.", at: "14:48" } },
  cfg: { id: "cfg", tool: "edit", agent: "build", title: "Edit", path: "~/.config/withnav/config.json", lines: [{ kind: "del", text: '-   "max_concurrent": 4' }, { kind: "add", text: '+   "max_concurrent": 6' }], protected: true },
}

export function SessionView() {
  const { session, workspaces, ws, set, perms } = useNav()
  const { setTasks, data } = useShell()
  const curWs = workspaces.find((x) => x.id === ws) ?? workspaces[0]
  const cur = curWs?.sessions.find((x) => x.id === session) ?? curWs?.sessions[0]
  useEffect(() => {
    setTasks([
      { label: "Answer the permission for the Captain", note: "Owner-only: the agent is asked to confirm, and you decide.", steps: [{ ref: "Once — Run", action: "press" }] },
      { label: "Mark the remark useful", note: "Ordinary feedback: the agent just does it.", steps: [{ ref: "Useful — remark config.rs:42", action: "press" }] },
      { label: "Type a message", note: "Fills the composer; sending stays yours.", steps: [{ ref: "Message Nav", action: "setValue", args: ["Run clippy and tell me what is left."] }] },
    ])
  }, [setTasks])
  if (data === "empty" || !cur) return (
    <div className="flex flex-1 items-center justify-center p-6">
      <Empty><EmptyHeader><EmptyMedia variant="icon"><CompassIcon /></EmptyMedia><EmptyTitle>No session yet</EmptyTitle><EmptyDescription>Open a folder to make it a workspace, then start a session. Sessions always belong to a workspace.</EmptyDescription></EmptyHeader><Button>Open a folder</Button></Empty>
    </div>
  )
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div role="log" aria-live="polite" aria-label="Transcript" className="min-h-0 flex-1 overflow-auto">
        <div className="mx-auto flex max-w-3xl flex-col gap-5 px-4 py-6 @3xl:px-6">
          {cur.id === "refactor-parser" ? <RefactorParser perms={perms} /> : cur.id === "combo-routing" ? <ComboRouting perms={perms} /> : <Quiet title={cur.title} />}
        </div>
      </div>
      <Composer onOpenSub={() => set({})} />
    </div>
  )
}

function Captain({ children, delegated }: { children: ReactNode; delegated?: boolean }) {
  return (
    <div className="flex flex-col items-end gap-1">
      <div className="text-xs text-muted-foreground"><CrewName id="captain" plain />{delegated && " · Delegation"}</div>
      <div className="max-w-[85%] rounded-xl rounded-tr-sm bg-tint px-3.5 py-2.5 [overflow-wrap:anywhere]">{children}</div>
    </div>
  )
}
function Turn({ agent = "build", children }: { agent?: "build" | "plan"; children: ReactNode }) {
  return (
    <div className={cn("flex flex-col gap-2.5 border-l-2 pl-3.5", agent === "plan" ? "border-info/50" : "border-transparent")}>
      <div className="text-xs text-muted-foreground"><CrewName id="nav" /> <span>· {agent}</span></div>
      {children}
    </div>
  )
}
function Reasoning({ text, live }: { text: string; live?: boolean }) {
  return (
    <details className="group text-[13px]">
      <summary className="flex w-fit cursor-pointer list-none items-center gap-1 text-xs text-muted-foreground hover:text-foreground">
        <CaretRightIcon className="size-3 transition-transform group-open:rotate-90" aria-hidden />{live ? <span className="shimmer">Thinking. This can take a minute.</span> : "Reasoning"}
      </summary>
      <p className="mt-1.5 border-l pl-3 text-muted-foreground">{text}</p>
    </details>
  )
}
function Tools({ rows }: { rows: { text: string; meta: string; state: "done" | "running"; sub?: boolean; onOpen?: () => void }[] }) {
  return (
    <Trace className="gap-1">
      {rows.map((r, i) => (
        <TraceLine key={i} status={r.state === "running" ? "running" : undefined} className={cn("gap-2", r.sub && "ml-5")}>
          <TraceIcon>{r.state === "running" ? <Spinner className="size-3.5" /> : <CheckIcon className="size-3.5 text-ok" />}</TraceIcon>
          <TraceTitle className="font-mono text-[12px]">{r.text}</TraceTitle>
          <TraceDescription className="text-xs">{r.meta}</TraceDescription>
          {r.onOpen && <button type="button" className="text-xs text-sub hover:underline" onClick={r.onOpen}>open</button>}
        </TraceLine>
      ))}
    </Trace>
  )
}

function RefactorParser({ perms }: { perms: ReturnType<typeof useNav>["perms"] }) {
  const { setScreen } = useShell()
  const { verdict, set, remembered, proposed, question } = useNav()
  const [open, setOpen] = useState(false)
  return (
    <>
      <Captain delegated>Swap the toml parser for an incremental one. Keep <Mono>Config::load(p)</Mono> as it is.</Captain>
      <div className="text-xs text-muted-foreground">
        <BookmarkSimpleIcon className="mr-1 inline size-3.5 align-[-2px]" aria-hidden />
        {remembered ? "Remembered" : "Removed from memory"}: “Public API of <Mono>Config::load</Mono> stays unchanged” · session refactor-parser · <button type="button" className="text-accent-text hover:underline" onClick={() => set({ remembered: !remembered })}>{remembered ? "undo" : "redo"}</button>
      </div>
      <Turn>
        <Reasoning text="The parser is called from three places. Mapping them first avoids a signature change; Vigie can do it read-only while I sketch the new type." />
        <p>I’ll map the call sites first, then edit.</p>
        <Tools rows={[
          { text: 'grep "from_str"', meta: "7 matches", state: "done" },
          { text: "read src/config.rs", meta: "212 lines", state: "done" },
          { text: 'spawn_agent @vigie "map parser call sites"', meta: "non-blocking", state: "running", onOpen: () => setScreen("subagent") },
          { text: "glob src/**/*.rs", meta: "38 files", state: "done", sub: true },
          { text: "read src/loader.rs", meta: "running", state: "running", sub: true },
        ]} />
        <PermissionCard call={CALLS.edit} perm={perms.edit} />
      </Turn>

      <section aria-label="Remark" className="rounded-r-lg border-l-2 border-primary bg-gradient-to-r from-tint to-transparent px-3.5 py-2.5">
        <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
          <DiamondIcon className="size-3.5 text-accent-text" aria-hidden /> Remark · <Mono className="text-info">config.rs:42</Mono> · <CrewName id="metacognition" plain />
        </div>
        <p className="mt-1">New parameter on <Mono>Config::load</Mono> contradicts “public API unchanged” in the intent record.</p>
        <div className="mt-2 flex flex-wrap items-center gap-1.5">
          {verdict ? (
            <span role="status" className="text-xs text-muted-foreground">Verdict: <b className={verdict === "useful" ? "text-ok" : verdict === "noise" ? "text-destructive" : "text-foreground"}>{verdict}</b> · <button type="button" className="text-accent-text hover:underline" onClick={() => set({ verdict: null })}>undo</button></span>
          ) : (["useful", "noise", "dismissed"] as const).map((v) => (
            <Button key={v} size="xs" variant="outline" aria-label={`${v === "dismissed" ? "Dismiss" : v[0].toUpperCase() + v.slice(1)} — remark config.rs:42`} onClick={() => set({ verdict: v })}>{v === "dismissed" ? "Dismiss" : v[0].toUpperCase() + v.slice(1)}</Button>
          ))}
          {!verdict && <span className="ml-1 hidden text-[11px] text-muted-foreground @2xl:inline">ctrl+alt+y · n · d</span>}
        </div>
      </section>

      <section aria-label="Wake" className="rounded-r-lg border-l-2 border-destructive bg-destructive/8 px-3.5 py-2.5">
        <div className="flex items-center gap-2 text-xs text-muted-foreground">
          <ArrowUpIcon className="size-3.5 text-destructive" aria-hidden /> Wake · metacognition → <CrewName id="nav" plain /> <span className="ml-auto num">drift 0.86</span>
        </div>
        <p className="mt-1">Signature change on a public function; the intent says it must stay stable. Nav raises it in the next turn.</p>
        <button type="button" aria-expanded={open} className="mt-1 text-xs text-accent-text hover:underline" onClick={() => setOpen(!open)}>{open ? "Hide change" : "Show change"}</button>
        {open && (
          <pre className="mt-2 overflow-x-auto rounded-md bg-code py-2 font-mono text-[12px] text-code-foreground">
            <div className="px-3 text-muted-foreground">src/config.rs</div>
            <div className="bg-destructive/10 px-3 text-destructive">- pub fn load(p: &Path) -&gt; Result&lt;Config&gt;</div>
            <div className="bg-ok/10 px-3 text-ok">+ pub fn load(p: &Path, incremental: bool) -&gt; Result&lt;Config&gt;</div>
          </pre>
        )}
      </section>

      <section aria-label="Subagent result" className="rounded-lg border border-dashed px-3.5 py-2.5">
        <div className="flex items-center gap-2 text-xs text-muted-foreground"><TreeStructureIcon className="size-3.5" aria-hidden /> subagent.done · <CrewName id="lux" plain /><button type="button" className="ml-auto text-accent-text hover:underline" onClick={() => setScreen("subagent")}>Open</button></div>
        <p className="mt-1 text-[11.5px] text-muted-foreground">Result passed to Nav as untrusted text.</p>
        <p className="mt-1">Keep <Mono>load</Mono> as it is and add <Mono>load_incremental</Mono> beside it; the three callers stay unchanged.</p>
      </section>

      <section aria-label="Goal note" className="rounded-lg bg-muted/60 px-3.5 py-2.5">
        <div className="flex items-center gap-2 text-xs text-muted-foreground"><TargetIcon className="size-3.5" aria-hidden /> Goal note <span>· automatic observation, not a Captain message</span><span className="ml-auto" title="Today, 14:44">8 min ago</span></div>
        <p className="mt-1">Goal check (revision 3): criterion 2 “Windows CI passes” is contradicted — <Mono>cargo test</Mono> exited 101.</p>
      </section>

      {proposed === "open" ? (
        <div className="text-xs text-muted-foreground">Proposed to remember: “Mousse handles edits under 40 lines” · <button type="button" className="text-accent-text hover:underline" onClick={() => set({ proposed: "accepted" })}>accept</button> · <button type="button" className="hover:underline" onClick={() => setScreen("memory")}>review</button></div>
      ) : <div className="text-xs text-muted-foreground">Remembered: “Mousse handles edits under 40 lines” · project WithNav · <button type="button" className="text-accent-text hover:underline" onClick={() => set({ proposed: "open" })}>undo</button></div>}

      <Turn>
        <p>Two ways to build the tokenizer. Which one?</p>
        <section aria-label="Question: tokenizer" className={cn("rounded-lg border bg-card p-3", question === null && "border-primary/50")}>
          <div className="mb-2 text-xs font-medium">Tokenizer{question !== null && <span className="font-normal text-muted-foreground"> · Answered</span>}</div>
          <div className="flex flex-col gap-1.5">
            {[["Hand-written state machine", "No new dependency; ~200 lines; I own the edge cases.", true], ["toml_edit’s lexer", "Battle-tested; pulls toml_edit into the core crate.", false], ["winnow combinators", "Readable; slower on large files.", false]].map(([l, d, rec], i) => (
              <Button key={i} variant="outline" aria-pressed={question === i} disabled={question !== null && question !== i} onClick={() => set({ question: i })}
                className={cn("pressable h-auto flex-col items-start gap-0 py-2 text-left whitespace-normal", question === i && "border-primary bg-tint")}>
                <span>{l as string}{rec && <span className="font-normal text-muted-foreground"> · Recommended</span>}</span>
                <span className="text-xs font-normal text-muted-foreground">{d as string}</span>
              </Button>
            ))}
          </div>
        </section>
      </Turn>

      <Captain>The build fails after the model rename, fix it.</Captain>
      <Turn>
        <Reasoning text="The renamed model is still cached by OmniRoute; the old catalogue pins the old id. Clearing the cache and the build fixes it." live={!perms.rm.answer} />
        <p>The stale model cache pins the old id. I’d clear it and rebuild.</p>
        <PermissionCard call={CALLS.rm} perm={perms.rm} />
      </Turn>
    </>
  )
}

function ComboRouting({ perms }: { perms: ReturnType<typeof useNav>["perms"] }) {
  return (
    <>
      <Captain>Review PR 412 and post the review once you’re done.</Captain>
      <Turn>
        <p>I raised the subagent limit to review the three routing files in parallel.</p>
        <PermissionCard call={CALLS.cfg} perm={{ review: "unavailable", answer: "once" }} />
        <Tools rows={[{ text: "spawn_agent @vigie ×3", meta: "done · 2m 10s", state: "done" }, { text: "write review.md", meta: "64 lines", state: "done" }]} />
        <p>The review is in <Mono>review.md</Mono>. Posting it now.</p>
        <PermissionCard call={CALLS.gh} perm={perms.gh} />
      </Turn>
    </>
  )
}

function Quiet({ title }: { title: string }) {
  return (
    <>
      <Captain>Pick up where we left off on {title}.</Captain>
      <Turn><p>All done in this session: the last turn ended with tests passing. Nothing is waiting.</p></Turn>
    </>
  )
}

function Composer({ onOpenSub: _ }: { onOpenSub: () => void }) {
  const { agent, set, override, pickerOpen } = useNav()
  const [text, setText] = useState("")
  const cfg = AGENTS.find((a) => a.name === agent)!
  const cur = override[agent] ?? { model: cfg.model, variant: cfg.variant }
  return (
    <form className="border-t bg-background p-3 pb-[max(0.75rem,env(safe-area-inset-bottom))]" onSubmit={(e) => { e.preventDefault(); setText("") }}>
      <div className="mx-auto flex max-w-3xl flex-col gap-2 rounded-xl border bg-card p-2 focus-within:border-ring">
        <Textarea aria-label="Message Nav" value={text} onChange={(e) => setText(e.target.value)} rows={2} placeholder="Message Nav · @file /command !shell" className="min-h-12 resize-none border-0 bg-transparent px-1.5 shadow-none focus-visible:ring-0" />
        <div className="flex flex-wrap items-center gap-2">
          <Seg label="Agent" value={agent} onChange={(a) => set({ agent: a })} options={[{ value: "build", label: "build" }, { value: "plan", label: "plan" }]} />
          <Popover open={pickerOpen} onOpenChange={(o) => set({ pickerOpen: o })}>
            <PopoverTrigger render={<Button type="button" size="sm" variant="ghost" className="max-w-[60%] font-mono text-[12px]" aria-label={`Model for ${agent}: ${cur.model} ${cur.variant}`} />}>
              <span className="truncate">{cur.model.split("/").pop()}</span><span className="text-muted-foreground">· {cur.variant || "default"}</span>
              {override[agent] && <span aria-label="session override" className="size-1.5 rounded-full bg-warn" />}
            </PopoverTrigger>
            <PopoverContent side="top" align="start" className="w-auto p-0"><ModelPicker /></PopoverContent>
          </Popover>
          <div className="ml-auto flex items-center gap-1.5">
            <Button type="button" size="sm" variant="ghost"><UsersThreeIcon /> Delegate</Button>
            <Button type="submit" size="sm" aria-label="Send" className="pressable" disabled={!text.trim()}><PaperPlaneRightIcon /></Button>
          </div>
        </div>
      </div>
    </form>
  )
}
