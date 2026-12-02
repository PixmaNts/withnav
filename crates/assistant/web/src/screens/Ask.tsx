import { useState } from "react";
import { ListBulletsIcon, PaperPlaneTiltIcon } from "@phosphor-icons/react";
import type { AskMessage, Decision } from "@/api/types";
import { useAsk, useAskThread, useClock, useDecisions } from "@/api/queries";
import { useArrivals } from "@/components/motion";
import { NotConnected, PageTitle } from "@/components/Page";
import { api } from "@/api/client";
import { Who } from "@/components/Who";
import { Button } from "@/components/ui/button";
import { fmtTime } from "@/lib/format";
import { navigate } from "@/lib/router";
import { cn } from "@/lib/utils";

function leadFor(n: number): string {
  if (n === 0) return "Nothing is yours right now.";
  return n === 1 ? "One thing is yours:" : `${n} things are yours:`;
}

/** The rows a Coordinator answer embeds: read from Work when it renders, so it can't go stale. */
function LiveRows({ open }: { open: Decision[] }) {
  if (!open.length) return null;
  return (
    <div className="overflow-hidden rounded-lg border border-border">
      {open.map((d) => (
        <button key={d.id} type="button" className="rowb flex-wrap items-start" onClick={() => navigate({ screen: "detail", id: d.item_id })}>
          <Who persona={d.asker} wrap className="flex-[0_0_86px] pt-px" />
          <span className="min-w-0 flex-[1_1_160px] [overflow-wrap:anywhere]">{d.title}</span>
          <span className="num whitespace-nowrap text-[12px] text-muted-foreground">{d.when_label}</span>
        </button>
      ))}
    </div>
  );
}

function CoordinatorMessage({ m, open, fresh }: { m: AskMessage; open: Decision[]; fresh: boolean }) {
  return (
    <div className={cn("ui-card flex min-w-0 max-w-[92%] flex-col gap-2 px-3.5 py-3 max-sm:max-w-full", fresh && "rise-in")}>
      <div className="text-[11.5px] font-semibold" style={{ color: "var(--nav)" }}>
        Coordinator
      </div>
      {m.text && <div className="leading-normal [overflow-wrap:anywhere]">{m.text}</div>}
      {m.embed === "needs_you" && (
        <>
          <div className="leading-normal">{leadFor(open.length)}</div>
          <LiveRows open={open} />
        </>
      )}
      {m.tail && <div className="leading-normal">{m.tail}</div>}
      {m.embed === "needs_you" && (
        <div className="flex items-start gap-1.5 text-[11.5px] leading-[1.45] text-muted-foreground">
          <ListBulletsIcon size={12} aria-hidden="true" className="mt-0.5 flex-none" />
          <span>Read live from Work. The list above changes when the work does; this chat is not where deadlines live.</span>
        </div>
      )}
    </div>
  );
}

export function AskScreen() {
  const { data: thread } = useAskThread();
  const { data: decisions } = useDecisions();
  const { data: clock } = useClock();
  const ask = useAsk();
  const [text, setText] = useState("");
  const isNew = useArrivals(thread?.map((m) => m.id));
  const open = (decisions ?? []).filter((d) => d.state === "open");

  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    const q = text.trim();
    if (!q || ask.isPending) return;
    ask.mutate(q);
    setText("");
  };

  return (
    <div className="flex min-w-0 max-w-[720px] flex-col gap-3.5">
      <PageTitle lead={<span className="text-[12.5px]">Same conversation as Telegram › General.</span>}>Ask the Coordinator</PageTitle>

      <div className="flex min-w-0 flex-col gap-3.5" aria-live="polite">
        {thread?.map((m) =>
          m.actor.kind === "owner" ? (
            <div
              key={m.id}
              className={cn("min-w-0 max-w-[85%] self-end rounded-xl bg-tint px-3 py-[9px] leading-[1.45] [overflow-wrap:anywhere]", isNew(m.id) && "rise-in")}
            >
              {m.text}
              <div className="num mt-[3px] text-right font-mono text-[10.5px] text-muted-foreground">{fmtTime(m.at, clock)}</div>
            </div>
          ) : (
            <CoordinatorMessage key={m.id} m={m} open={open} fresh={isNew(m.id)} />
          ),
        )}
      </div>

      {!api.features.ask ? (
        <NotConnected>This assistant doesn’t take questions on the web yet. Ask in Telegram › General; what it creates shows up in Today and Work.</NotConnected>
      ) : (
      <form onSubmit={submit} className="flex min-w-0 items-center gap-2 rounded-lg border border-border bg-card py-1.5 pl-3 pr-1.5 focus-within:border-[var(--ac)]">
        <input
          type="text"
          value={text}
          onChange={(e) => setText(e.target.value)}
          placeholder="Ask about your week, a bill, a workflow…"
          aria-label="Ask the Coordinator"
          enterKeyHint="send"
          autoComplete="off"
          className="min-w-0 flex-1 bg-transparent py-1 text-[16px] text-foreground outline-none placeholder:text-muted-foreground"
        />
        <Button type="submit" variant="primary" size="compact" disabled={!text.trim() || ask.isPending} aria-label="Send" className="max-sm:min-h-11 max-sm:min-w-11">
          <PaperPlaneTiltIcon />
          <span className="max-sm:hidden">Send</span>
        </Button>
      </form>
      )}
    </div>
  );
}
