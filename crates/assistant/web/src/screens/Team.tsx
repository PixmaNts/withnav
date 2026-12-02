import { CheckIcon, PaperPlaneTiltIcon, QuestionIcon } from "@phosphor-icons/react";
import type { Conversation, Persona } from "@/api/types";
import { useClock, useConversations, usePersonas, useRouted, useRoutes } from "@/api/queries";
import { Chip, SectionLabel } from "@/components/Chip";
import { NotConnected, PageTitle } from "@/components/Page";
import { api } from "@/api/client";
import { PERSONA, Who } from "@/components/Who";
import { fmtTime } from "@/lib/format";
import { navigate } from "@/lib/router";
import { cn } from "@/lib/utils";

/** A sentence that says what would appear in an empty list, never a bordered empty box. */
function Empty({ children, className }: { children: React.ReactNode; className?: string }) {
  return <div className={cn("border-t border-border py-2 text-[12.5px] leading-[1.45] text-muted-foreground", className)}>{children}</div>;
}

function openConversation(c: Conversation) {
  if (c.target.kind === "item") navigate({ screen: "detail", id: c.target.id });
  else if (c.target.kind === "workflow") navigate({ screen: "studio", id: c.target.id });
  else navigate({ screen: "ask" });
}

function PersonaCard({ p }: { p: Persona }) {
  const open = `${p.open_items} open item${p.open_items === 1 ? "" : "s"}`;
  return (
    <div className="ui-card flex min-w-0 flex-col gap-2 p-3.5">
      <div className="flex flex-wrap items-center gap-2">
        <span className="size-2.5 flex-none rounded-[3px]" style={{ background: PERSONA[p.id].color }} />
        <span className="min-w-0 text-[14px] font-semibold [overflow-wrap:anywhere]">{p.name}</span>
        <Chip className="ml-auto whitespace-normal">
          <PaperPlaneTiltIcon size={11} aria-hidden="true" className="flex-none" />
          <span className="min-w-0 [overflow-wrap:anywhere]">Telegram › {p.topic}</span>
        </Chip>
      </div>
      <div className="text-[12.5px] leading-[1.45]">{p.role}</div>

      <SectionLabel className="mt-1">Without asking</SectionLabel>
      {p.without_asking.length ? (
        p.without_asking.map((c) => (
          <div key={c} className="flex items-start gap-1.5 text-[12.5px] leading-[1.45]">
            <CheckIcon size={14} aria-hidden="true" className="mt-0.5 flex-none text-ok" />
            <span className="min-w-0">{c}</span>
          </div>
        ))
      ) : (
        <div className="text-[12.5px] text-muted-foreground">Nothing: it asks before every action.</div>
      )}

      <SectionLabel className="mt-1">Asks you first</SectionLabel>
      {p.asks_first.length ? (
        p.asks_first.map((c) => (
          <div key={c} className="flex items-start gap-1.5 text-[12.5px] leading-[1.45]">
            <QuestionIcon size={14} aria-hidden="true" className="mt-0.5 flex-none text-muted-foreground" />
            <span className="min-w-0">{c}</span>
          </div>
        ))
      ) : (
        <div className="text-[12.5px] text-muted-foreground">Nothing listed yet.</div>
      )}

      <div className="mt-1 text-[12px] leading-[1.45] text-muted-foreground">
        {p.workflows.length ? `Owns: ${p.workflows.join(", ")}` : "Owns no workflow yet"} ·{" "}
        <a
          href="#/work"
          onClick={(e) => {
            e.preventDefault();
            navigate({ screen: "work" });
          }}
        >
          {open}
        </a>
      </div>
    </div>
  );
}

export function TeamScreen() {
  const { data: personas } = usePersonas();
  const { data: routes } = useRoutes();
  const { data: routed } = useRouted();
  const { data: convs } = useConversations();
  const { data: clock } = useClock();

  return (
    <div className="flex flex-col gap-1.5">
      <PageTitle inline lead="Who acts for you, what each may do without asking, and where each one talks to you.">
        Team and channels
      </PageTitle>

      <div className="mt-3 flex flex-wrap items-start gap-[22px]">
        {/* Left: who, and where they talk */}
        <div className="flex min-w-0 flex-[999_1_460px] flex-col gap-[18px]">
          {personas &&
            (personas.length ? (
              <div className="grid gap-3 [grid-template-columns:repeat(auto-fill,minmax(min(250px,100%),1fr))]">
                {personas.map((p) => (
                  <PersonaCard key={p.id} p={p} />
                ))}
              </div>
            ) : (
              <div className="text-[12.5px] text-muted-foreground">No personas yet. Each one shows here with what it may do without asking.</div>
            ))}

          <div className="ui-card overflow-hidden">
            <SectionLabel className="px-3 py-2.5">Telegram group “Home” · topics</SectionLabel>
            {routes &&
              (routes.length ? (
                routes.map((r) => (
                  <div key={r.topic} className="flex flex-wrap items-baseline gap-x-3 gap-y-2 border-t border-border px-3 py-[9px]">
                    <span className="min-w-0 flex-[0_0_90px] font-medium [overflow-wrap:anywhere]">{r.topic}</span>
                    <span className="min-w-0 flex-[0_0_110px]">
                      <Who persona={r.persona} wrap />
                    </span>
                    <span className="min-w-0 flex-[1_1_240px] text-[12.5px] leading-[1.45] text-muted-foreground">{r.gets}</span>
                  </div>
                ))
              ) : (
                <div className="border-t border-border px-3 py-[9px] text-[12.5px] text-muted-foreground">No topics yet. Each topic shows here with the persona that talks in it.</div>
              ))}
          </div>

          <div className="rounded-lg border border-border bg-panel px-3.5 py-3 text-[12.5px] leading-normal">
            <span className="font-semibold">Routing rule.</span> A proactive question goes to the topic of the persona that owns the work, and only
            there; General gets the morning digest and what you ask there. Whatever surface you answer on, the question closes everywhere and the
            other surface shows how it was answered.
          </div>
        </div>

        {/* Right: what went where, and what each conversation created */}
        <div className="flex min-w-0 flex-[1_1_280px] flex-col gap-[18px]">
          <section>
            <SectionLabel>Recently routed</SectionLabel>
            {!api.features.channels && <NotConnected className="mb-2">Telegram routing history isn’t reported to the web yet.</NotConnected>}
            {routed &&
              (routed.length ? (
                <>
                  {routed.map((r) => (
                    <div key={r.id} className="border-t border-border py-2 text-[12.5px] leading-[1.45]">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="num font-mono text-[11px] text-muted-foreground">{fmtTime(r.at, clock)}</span>
                        <Who persona={r.persona} />
                        <span className="min-w-0 text-muted-foreground [overflow-wrap:anywhere]">→ {r.topic}</span>
                      </div>
                      <div className="mt-0.5 min-w-0 [overflow-wrap:anywhere]">{r.text}</div>
                      <div className={cn("mt-0.5 text-[11.5px]", r.live ? "text-at" : "text-muted-foreground")}>{r.state}</div>
                    </div>
                  ))}
                  <div className="mt-1.5 text-[12px] text-muted-foreground">None of these was also posted in General.</div>
                </>
              ) : (
                <Empty>Nothing routed yet. Questions and offers show here with where they went.</Empty>
              ))}
          </section>

          <section>
            <SectionLabel>Conversations</SectionLabel>
            {!api.features.channels && <NotConnected className="mb-2">Conversations from Telegram and Ask aren’t reported to the web yet.</NotConnected>}
            {convs &&
              (convs.length ? (
                <div className="border-t border-border">
                  {convs.map((c) => (
                    <button key={c.id} type="button" className="rowb flex-col items-start gap-0.5 px-0 py-2" onClick={() => openConversation(c)}>
                      <span className="flex flex-wrap items-center gap-2">
                        <Who persona={c.persona} />
                        <span className="text-[11.5px] text-muted-foreground">
                          {c.topic} · {fmtTime(c.at, clock)}
                        </span>
                      </span>
                      <span className="min-w-0 text-[12.5px] [overflow-wrap:anywhere]">{c.title}</span>
                      <span className="min-w-0 text-[11.5px] text-muted-foreground [overflow-wrap:anywhere]">{c.link_label}</span>
                    </button>
                  ))}
                </div>
              ) : (
                <Empty>No conversations yet. What you ask in Telegram or here shows up with what it created.</Empty>
              ))}
            <div className="mt-1.5 text-[12px] leading-[1.45] text-muted-foreground">
              Conversations link to work items and workflow versions. Deadlines and completed actions live there, never only in a chat.
            </div>
          </section>
        </div>
      </div>
    </div>
  );
}
