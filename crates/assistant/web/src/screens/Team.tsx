import { CheckIcon, PaperPlaneTiltIcon, QuestionIcon } from "@phosphor-icons/react";
import type { Conversation, Persona } from "@/api/types";
import { useClock, useConversations, usePersonas, useRouted, useRoutes, useTelegram } from "@/api/queries";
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
        <span className="size-2.5 flex-none rounded-[3px]" style={{ background: PERSONA[p.id]?.color ?? "var(--mu)" }} />
        <span className="min-w-0 text-[14px] font-semibold [overflow-wrap:anywhere]">{p.name}</span>
        <Chip className="ml-auto whitespace-normal">
          <PaperPlaneTiltIcon size={11} aria-hidden="true" className="flex-none" />
          <span className="min-w-0 [overflow-wrap:anywhere]">Profile topic: {p.topic}</span>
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
  const channel = useTelegram();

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
            <SectionLabel className="px-3 py-2.5">Telegram · topics</SectionLabel>
            {api.telegram ? (channel.isError ? <Empty>Could not load Telegram status.</Empty> : channel.data ? <>
              <div className="border-t border-border px-3 py-[9px] text-[12.5px]">
                {channel.data.enabled ? `Status: ${channel.data.health.status}` : "Telegram disabled"} · Last poll: {channel.data.health.last_poll_at == null ? "unknown" : fmtTime(new Date(channel.data.health.last_poll_at * 1000).toISOString(), clock)} · Retry: {channel.data.health.retry_at ? fmtTime(new Date(channel.data.health.retry_at * 1000).toISOString(), clock) : "none"}
                <br />Polling state is not tied to the current destination. Gap: {channel.data.health.gap_at == null ? "none recorded" : fmtTime(new Date(channel.data.health.gap_at * 1000).toISOString(), clock)}
                <br />Failed: {channel.data.health.failed_deliveries ?? "unknown"} · Ambiguous: {channel.data.health.ambiguous_sends ?? "unknown"}
                {channel.data.health.error && <div>{channel.data.health.error}</div>}
                {channel.data.health.repair_needed.map((r, i) => <div key={i}>Repair needed: {r.kind}{r.topic_id != null ? ` · topic ${r.topic_id}` : ""}{r.persona_id ? ` · ${r.persona_id}` : ""}</div>)}
                {channel.data.health.unattributed_repairs_omitted && <div>Repairs without owner attribution are not shown.</div>}
              </div>
              {channel.data.routes.length ? channel.data.routes.map(r => <div key={r.topic_id} className="border-t border-border px-3 py-[9px] text-[12.5px]">{r.topic_id === 1 ? "General" : `Topic ${r.topic_id}`} · {r.persona_id}</div>) : <Empty>No configured topics.</Empty>}
            </> : <Empty>Loading Telegram status…</Empty>) : routes &&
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
            <span className="font-semibold">Routing rule.</span> A proactive question goes to the configured topic of the persona that owns the work. Delivery and decision resolution are reported separately.
          </div>
        </div>

        {/* Right: what went where, and what each conversation created */}
        <div className="flex min-w-0 flex-[1_1_280px] flex-col gap-[18px]">
          <section>
            <SectionLabel>{api.telegram ? "Recorded delivery intents" : "Recently routed"}</SectionLabel>
            {api.telegram ? (channel.isError ? <Empty>Could not load routing history.</Empty> : channel.data ? (channel.data.history.length ? channel.data.history.map(r => <div key={r.id} className="border-t border-border py-2 text-[12.5px] leading-[1.45]">
              <div>{r.recorded_at == null ? "Time unknown" : fmtTime(new Date(r.recorded_at * 1000).toISOString(), clock)} · {r.persona_id ?? "Persona unknown"} → {r.topic_id === 1 ? "General" : `topic ${r.topic_id}`}</div>
              <div>{r.kind === "decision" ? "Decision" : "Notification"} · {r.delivery_state}{r.done_outcome ? ` (${r.done_outcome})` : ""}{r.decision_status ? ` · ${r.decision_status}` : ""}{r.answered_via ? ` via ${r.answered_via}` : ""}</div>
            </div>) : <Empty>No recorded delivery intents.</Empty>) : <Empty>Loading routing history…</Empty>) : routed &&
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
            {api.telegram ? <NotConnected className="mb-2">Conversations from Telegram and Ask aren’t reported to the web yet.</NotConnected> : convs &&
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
            {!api.telegram && <div className="mt-1.5 text-[12px] leading-[1.45] text-muted-foreground">
              Conversations link to work items and workflow versions. Deadlines and completed actions live there, never only in a chat.
            </div>}
          </section>
        </div>
      </div>
    </div>
  );
}
