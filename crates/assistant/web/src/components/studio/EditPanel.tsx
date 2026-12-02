import { useRef, useState } from "react";
import { ChatTextIcon, CheckIcon, ClockIcon, PaperPlaneRightIcon, ShieldIcon } from "@phosphor-icons/react";
import { useActivateEdit, useAnswerEdit, useDiscardEdit, useEditSuggestions, useRevertEdit, useStartEdit, useWorkflowEdit } from "@/api/queries";
import type { WorkflowEdit } from "@/api/types";
import { SectionLabel } from "@/components/Chip";
import { useArrivals } from "@/components/motion";
import { actorColor, actorName, Who } from "@/components/Who";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  AlertDialog, AlertDialogCancel, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { cn } from "@/lib/utils";
import { NotConnected } from "@/components/Page";
import { api } from "@/api/client";

type Proposal = NonNullable<WorkflowEdit["proposal"]>;

// A permanent delete can't be undone by Revert: the mail is gone. The API has no flag for it yet,
// so it is read from the permission being granted.

/**
 * "Change it with the Coordinator": the owner asks, the Coordinator asks one clarifying question,
 * then shows the classification, the diff, replayed test cases and the effect on open work.
 * Nothing changes until Activate; a new permission needs an explicit grant first.
 */
export function EditPanel({ workflowId }: { workflowId: string }) {
  const edit = useWorkflowEdit(workflowId);
  const suggestions = useEditSuggestions(workflowId);
  const start = useStartEdit();
  const answer = useAnswerEdit();
  const revert = useRevertEdit();
  const discard = useDiscardEdit();
  const e = edit.data ?? null;
  const busy = start.isPending || answer.isPending || revert.isPending || discard.isPending;

  const msgKey = (i: number) => `${e?.id}:m${i}`;
  const reviewKey = e?.proposal ? `${e.id}:review:${e.proposal.to_version}:${e.proposal.diff.map((l) => l.sign + l.text).join("\n")}` : null;
  const doneKey = e?.done ? `${e.id}:done:${e.done.title}` : null;
  const fresh = useArrivals(
    edit.isPending ? undefined : [...(e?.messages ?? []).map((_, i) => msgKey(i)), ...(reviewKey ? [reviewKey] : []), ...(doneKey ? [doneKey] : [])],
  );

  const waitingOnChoice = e?.phase === "clarify" && e.messages.some((m) => m.options?.length);
  const showChips = !e || e.phase === "active" || e.phase === "reverted" || (e.phase === "clarify" && !waitingOnChoice);
  const sug = suggestions.data;

  return (
    <aside aria-label="Change it with the Coordinator" className="flex min-w-0 flex-[1_1_300px] flex-col rounded-lg border border-border bg-panel">
      <div className="border-b border-border px-3.5 py-3">
        <h2 className="m-0 flex flex-wrap items-center gap-2 text-[13px] font-semibold">
          Change it with the <Who persona="coord" className="text-[13px] text-foreground" />
        </h2>
        <p className="mt-[3px] mb-0 text-[12px] leading-[1.45] text-muted-foreground">Nothing changes until you activate. You see the diff and the test results first.</p>
      </div>

      {!api.features.workflowEdit && (
        <NotConnected className="m-3.5">Changing a workflow with the Coordinator isn’t available on this assistant yet. The workflow above is what runs.</NotConnected>
      )}
      <div className={cn("flex flex-col gap-2.5 px-3.5 py-3", !api.features.workflowEdit && "hidden")}>
        {showChips && sug && (
          <>
            <div className="text-[12px] text-muted-foreground">{sug.lead}</div>
            {sug.items.length > 0 && (
              <div className="flex flex-col gap-1.5">
                {sug.items.map((c) => (
                  <Button
                    key={c.id}
                    className="h-auto justify-start text-left whitespace-normal max-sm:flex-none"
                    disabled={c.active || busy}
                    onClick={() => start.mutate({ workflowId, request: c.id })}
                  >
                    <ChatTextIcon />
                    <span className="min-w-0">{c.active ? `${c.label} (active)` : c.label}</span>
                  </Button>
                ))}
              </div>
            )}
          </>
        )}

        {e?.phase !== "active" &&
          e?.messages.map((m, i) => {
            const own = m.actor.kind === "owner";
            const opts = e.phase === "clarify" ? m.options ?? [] : [];
            return (
              <div
                key={msgKey(i)}
                className={cn(
                  "min-w-0 rounded-[10px]",
                  own ? "max-w-[90%] self-end bg-tint px-2.5 py-2" : "border border-border bg-card px-[11px] py-[9px]",
                  fresh(msgKey(i)) && "rise-in",
                )}
              >
                <div className="mb-[3px] text-[11.5px] font-semibold" style={{ color: actorColor(m.actor) }}>
                  {actorName(m.actor)}
                </div>
                <div className="text-[12.5px] leading-normal [overflow-wrap:anywhere]">{m.text}</div>
                {opts.length > 0 && (
                  <div className="mt-2 flex flex-col gap-1.5">
                    {opts.map((o) => (
                      <Button key={o.id} variant="choice" className="w-full max-sm:flex-none" disabled={busy} onClick={() => answer.mutate({ editId: e.id, optionId: o.id })}>
                        <span className="font-medium">{o.label}</span>
                        <span className="text-[11.5px] font-normal text-muted-foreground">{o.sub}</span>
                      </Button>
                    ))}
                  </div>
                )}
              </div>
            );
          })}

        {e?.phase === "review" && e.proposal && reviewKey && (
          <Review key={reviewKey} edit={e} proposal={e.proposal} arriving={fresh(reviewKey)} onDiscard={() => discard.mutate(e.id)} discarding={discard.isPending} />
        )}

        {e?.phase === "active" && e.done && doneKey && (
          <div className={cn("ui-card flex flex-col gap-1.5 px-3 py-2.5", fresh(doneKey) && "rise-in")} role="status">
            <div className="flex items-center gap-1.5 font-semibold">
              <CheckIcon size={14} className="flex-none text-ok" aria-hidden />
              <span className="min-w-0 [overflow-wrap:anywhere]">{e.done.title}</span>
            </div>
            <div className="text-[12.5px] leading-normal">{e.done.text}</div>
            <div className="flex flex-wrap gap-2">
              <Button disabled={busy} onClick={() => revert.mutate(e.id)}>
                Revert to the previous version
              </Button>
              <Button variant="ghost" disabled={busy} onClick={() => discard.mutate(e.id)}>
                Close
              </Button>
            </div>
          </div>
        )}

        {(start.isError || answer.isError || revert.isError || discard.isError) && (
          <div className="text-[12px] text-bad" role="alert">
            That didn’t reach the Coordinator. Try again.
          </div>
        )}
      </div>

      <PromptBar disabled={start.isPending} onSend={(text) => start.mutate({ workflowId, request: text })} />
    </aside>
  );
}

function Review({
  edit,
  proposal: p,
  arriving,
  onDiscard,
  discarding,
}: {
  edit: WorkflowEdit;
  proposal: Proposal;
  arriving: boolean;
  onDiscard: () => void;
  discarding: boolean;
}) {
  const activate = useActivateEdit();
  const [grant, setGrant] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const needsGrant = p.permission_delta.length > 0;
  const permanent = needsGrant && p.irreversible;
  const label = `${needsGrant ? "Grant and activate" : "Activate"} ${p.to_version}`;
  const passed = p.tests.filter((t) => t.pass).length;
  const newPerm = p.classification === "new_permission";
  const busy = activate.isPending || discarding;

  const run = () => activate.mutate({ editId: edit.id, grant });

  return (
    <div className={cn("flex flex-col gap-2.5", arriving && "rise-in")}>
      <div
        className={cn("rounded-lg border px-3 py-2.5", newPerm ? "border-warn bg-[color-mix(in_srgb,var(--or)_8%,transparent)]" : "border-border bg-card")}
      >
        <div className="flex items-center gap-1.5 font-semibold">
          {newPerm ? <ShieldIcon size={14} className="flex-none" aria-hidden /> : <ClockIcon size={14} className="flex-none" aria-hidden />}
          {p.banner_title}
        </div>
        <div className="mt-[3px] text-[12.5px] leading-[1.45]">{p.banner_text}</div>
      </div>

      <div className="ui-card min-w-0 overflow-hidden">
        <div className="border-b border-border px-2.5 py-2">
          <SectionLabel>
            Diff · {p.from_version} → {p.to_version}
          </SectionLabel>
          <div className="mt-0.5 font-mono text-[10.5px] break-all text-muted-foreground">{p.file}</div>
        </div>
        <div className="scrolly overflow-x-auto py-1.5" tabIndex={0} role="region" aria-label="Diff">
          <div className="w-max min-w-full">
            {p.diff.map((l, i) => (
              <div
                key={i}
                className={cn(
                  "px-2.5 font-mono text-[11.5px] leading-[1.6] whitespace-pre",
                  l.sign === "+" && "bg-[color-mix(in_srgb,var(--gr)_14%,transparent)]",
                  l.sign === "-" && "bg-[color-mix(in_srgb,var(--rd)_12%,transparent)]",
                  l.sign === " " && "text-muted-foreground",
                )}
              >
                <span className="sr-only">{l.sign === "+" ? "added: " : l.sign === "-" ? "removed: " : ""}</span>
                {`${l.sign} ${l.text}`}
              </div>
            ))}
          </div>
        </div>
      </div>

      <div className="ui-card overflow-hidden">
        <SectionLabel className="border-b border-border px-2.5 py-2" aside={<span className={passed === p.tests.length ? "text-ok" : "text-bad"}>{`${passed} of ${p.tests.length} pass`}</span>}>
          Test cases
        </SectionLabel>
        {p.tests.map((t, i) => (
          <div key={i} className={cn("grid grid-cols-[16px_minmax(0,1fr)] gap-2 px-2.5 py-[7px] text-[12px] leading-[1.45]", i > 0 && "border-t border-border")}>
            <CheckIcon size={14} className={cn("mt-0.5", t.pass ? "text-ok" : "text-bad")} aria-label={t.pass ? "passes" : "fails"} />
            <div className="min-w-0">
              <div>{t.name}</div>
              <div className="text-muted-foreground">{t.result}</div>
            </div>
          </div>
        ))}
      </div>

      <div className="text-[12.5px] leading-normal">
        <span className="text-muted-foreground">Effect on open work: </span>
        {p.effect}
      </div>

      {needsGrant && (
        <label className="flex cursor-pointer items-start gap-2 rounded-md border border-warn px-2.5 py-2 text-[12.5px] leading-[1.45]">
          <Checkbox checked={grant} onCheckedChange={(v) => setGrant(v)} className="mt-0.5" />
          <span>
            {p.grant_label ?? "Allow this new permission"}
            <span className="mt-0.5 block font-mono text-[11px] text-muted-foreground">{p.permission_delta.join(" · ")}</span>
          </span>
        </label>
      )}

      <div className="flex flex-wrap gap-2">
        <Button variant="primary" disabled={busy || (needsGrant && !grant)} onClick={() => (permanent ? setConfirm(true) : run())}>
          {label}
        </Button>
        <Button disabled={busy} onClick={onDiscard}>
          Discard
        </Button>
      </div>
      {activate.isError && (
        <div className="text-[12px] text-bad" role="alert">
          It wasn’t activated. Try again.
        </div>
      )}

      {permanent && (
        <AlertDialog open={confirm} onOpenChange={setConfirm}>
          <AlertDialogContent initialFocus={cancelRef}>
            <AlertDialogHeader>
              <AlertDialogTitle>Allow permanent deletion?</AlertDialogTitle>
              <AlertDialogDescription>{p.banner_text}</AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel ref={cancelRef}>Cancel</AlertDialogCancel>
              <Button
                variant="destructive"
                onClick={() => {
                  setConfirm(false);
                  run();
                }}
              >
                {label}
              </Button>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      )}
    </div>
  );
}

function PromptBar({ onSend, disabled }: { onSend: (text: string) => void; disabled: boolean }) {
  const [text, setText] = useState("");
  const send = (ev: React.FormEvent) => {
    ev.preventDefault();
    const t = text.trim();
    if (!t) return;
    onSend(t);
    setText("");
  };
  return (
    <form onSubmit={send} className="mt-auto border-t border-border px-3 py-2.5">
      <div className="flex items-center gap-2 rounded-lg border border-border bg-card py-1 pr-1 pl-2.5 focus-within:border-[var(--ac)]">
        <input
          value={text}
          onChange={(ev) => setText(ev.target.value)}
          placeholder="Ask the Coordinator to change this workflow…"
          aria-label="Ask the Coordinator to change this workflow"
          enterKeyHint="send"
          className="min-h-9 min-w-0 flex-1 border-0 bg-transparent text-[16px] text-foreground outline-none placeholder:text-muted-foreground"
        />
        <Button type="submit" variant="ghost" size="icon" className="size-9 max-sm:size-11" aria-label="Send" disabled={disabled || !text.trim()}>
          <PaperPlaneRightIcon size={16} />
        </Button>
      </div>
    </form>
  );
}
