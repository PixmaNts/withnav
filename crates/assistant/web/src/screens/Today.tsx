import { useState } from "react";
import NumberFlow from "@number-flow/react";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { ArrowsClockwiseIcon, CaretRightIcon, CheckIcon, ClockIcon, QuestionIcon, TagIcon } from "@phosphor-icons/react";
import type { Activity, Clock, Decision, Source, Suggestion, WorkItem } from "@/api/types";
import {
  useActivities, useClock, useDecisions, useDismissSuggestion, useFixSource, useRestoreSuggestion, useSources, useSuggestions,
  useToday, useWorkItems,
} from "@/api/queries";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { Chip, SectionLabel } from "@/components/Chip";
import { DecisionCard } from "@/components/DecisionCard";
import { Icon } from "@/components/Icon";
import { Fold, FOLD_OUT, useArrivals, useFoldMotion, useInstant, useLingering } from "@/components/motion";
import { PageTitle } from "@/components/Page";
import { Who } from "@/components/Who";
import { dayKey, fmtDay, fmtTime } from "@/lib/format";
import { navigate } from "@/lib/router";
import { cn } from "@/lib/utils";

const open = (id: string) => () => navigate({ screen: "detail", id });

// ---------- Needs you ----------

function NeedsYou({ decisions }: { decisions: Decision[] }) {
  const lingering = useLingering(decisions, (d) => d.state === "open");
  const shown = decisions.filter((d) => d.state === "open" || lingering(d.id));
  const count = decisions.filter((d) => d.state === "open").length;
  const fold = useFoldMotion();
  const reduced = useReducedMotion();
  const instant = useInstant();
  const layout = reduced || instant ? false : "position";
  return (
    <section className="mb-6">
      <SectionLabel className="text-at" aside="Each one answers in a single gesture">
        Needs you
        <Chip className="num text-at">
          <NumberFlow value={count} />
        </Chip>
      </SectionLabel>
      <Fold show={shown.length === 0}>
        <div className="pt-2">
          <div className="ui-card flex items-center gap-2.5 p-4 text-muted-foreground">
            <CheckIcon size={14} className="text-ok" aria-hidden />
            Nothing needs you. The team will ask here, once, when your judgment helps.
          </div>
        </div>
      </Fold>
      <div className="relative mt-2 flex flex-col">
        <AnimatePresence initial={false} mode="popLayout">
          {shown.map((d) => (
            <motion.div
              key={d.id}
              layout={layout}
              transition={{ layout: FOLD_OUT }}
              initial={fold.initial}
              animate={fold.animate}
              // popLayout lifts the leaving card out of the flow, so the cards below close the gap together.
              exit={reduced || instant ? fold.exit : { opacity: 0, transition: FOLD_OUT }}
            >
              <div className="pb-2.5">
                <DecisionCard decision={d} onOpen={open(d.item_id)} />
              </div>
            </motion.div>
          ))}
        </AnimatePresence>
      </div>
    </section>
  );
}

// ---------- Couldn't check ----------

function SourceProblems({ sources, clock }: { sources: Source[]; clock?: Clock }) {
  const fix = useFixSource();
  const lingering = useLingering(sources, (x) => x.state === "couldnt_check");
  const shown = sources.filter((x) => x.state === "couldnt_check" || lingering(x.id));
  const back = shown.length > 0 && shown.every((x) => x.state === "ok");
  return (
    <Fold show={shown.length > 0}>
      <section className="pb-6">
        <SectionLabel aside="Not the same as “nothing new”">{back ? "Back in reach" : "Couldn’t check"}</SectionLabel>
        {shown.map((x) => {
          const bad = x.state === "couldnt_check";
          return (
            <div
              key={x.id}
              className={cn(
                "mt-2 mb-1.5 flex flex-wrap items-start gap-3 rounded-lg border px-3.5 py-3 transition-[background-color,border-color] duration-300",
                bad ? "border-dashed border-warn bg-[color-mix(in_srgb,var(--or)_6%,transparent)]" : "border-solid border-border bg-card",
              )}
            >
              {bad ? <QuestionIcon size={18} className="mt-px flex-none text-warn" aria-hidden /> : <CheckIcon size={18} className="mt-px flex-none text-ok" aria-hidden />}
              <div className="min-w-0 flex-[1_1_260px]">
                <div className="font-medium [overflow-wrap:anywhere]">{bad ? `${x.label} — couldn’t check` : `${x.label} reconnected`}</div>
                <p className="m-0 mt-[3px] leading-normal">
                  {x.detail ?? (bad ? `Last successful check ${x.last_ok_at ? fmtTime(x.last_ok_at, clock) : "never"}.` : "Checked: nothing new.")}
                </p>
              </div>
              {bad && x.fix && (
                <Button disabled={fix.isPending} onClick={() => fix.mutate({ id: x.id, fixId: x.fix!.id })}>
                  <ArrowsClockwiseIcon />
                  {x.fix.label}
                </Button>
              )}
            </div>
          );
        })}
      </section>
    </Fold>
  );
}

// ---------- The team is handling ----------

function TeamHandling({ items, sources, clock }: { items: WorkItem[]; sources: Source[]; clock?: Clock }) {
  const team = items.filter((it) => it.group === "team" || it.group === "outside" || it.group === "watching");
  const ok = sources.filter((x) => x.state === "ok");
  return (
    <section className="mb-6">
      <SectionLabel aside="No action from you">The team is handling</SectionLabel>
      {team.length > 0 ? (
        <div className="ui-card mt-2 overflow-hidden">
          {team.map((it) => (
            <button key={it.id} type="button" className="rowb flex-wrap" onClick={open(it.id)}>
              <Who persona={it.persona} className="flex-[0_0_92px]" />
              <span className="min-w-0 flex-[1_1_300px] leading-[1.45]">
                <span className="font-medium">{it.title}</span>
                <span className="text-muted-foreground"> — {it.short}</span>
              </span>
              <CaretRightIcon size={14} className="text-muted-foreground" aria-hidden />
            </button>
          ))}
        </div>
      ) : (
        <div className="ui-card mt-2 px-4 py-3.5 leading-normal text-muted-foreground">
          Nothing in progress. The team picks up work from your workflows and from what you ask, and lists it here.
        </div>
      )}
      {ok.length > 0 && (
        <div className="mt-2 flex flex-wrap items-center gap-1.5 text-[12px] text-muted-foreground">
          <CheckIcon size={14} className="text-ok" aria-hidden />
          <span>Checked fine:</span>
          {ok.map((x) => {
            const label = `${x.label} · ${x.checked_at ? `${fmtTime(x.checked_at, clock)} · ` : ""}${x.summary}`;
            return (
              <Chip key={x.id} title={x.address ? `${label} (${x.address})` : label} className="whitespace-normal [overflow-wrap:anywhere]">
                {label}
              </Chip>
            );
          })}
        </div>
      )}
    </section>
  );
}

// ---------- Worth a look ----------

function WorthALook({ suggestions, clock }: { suggestions: Suggestion[]; clock?: Clock }) {
  const dismiss = useDismissSuggestion();
  const restore = useRestoreSuggestion();
  const fold = useFoldMotion();
  const lingering = useLingering(suggestions, (x) => x.state === "active");
  const cards = suggestions.filter((x) => x.state === "active" || (x.state === "dismissed" && lingering(x.id)));
  const gone = suggestions.filter((x) => x.state !== "active" && !lingering(x.id));
  const expired = gone.filter((x) => x.state === "expired");
  const hidden = gone.filter((x) => x.state === "dismissed");
  const goneLine = (list: Suggestion[], verb: (n: number) => string) =>
    list.length > 0 && (
      <div className="flex flex-wrap items-center gap-1.5 text-[12.5px] text-muted-foreground">
        <ClockIcon size={14} aria-hidden />
        {verb(list.length)} {list[0]!.after_text}
        <Button variant="link" onClick={open(list[0]!.item_id)}>
          Open the watch
        </Button>
      </div>
    );
  return (
    <section>
      <SectionLabel aside="Optional. Leaves on its own when it stops being useful.">Worth a look</SectionLabel>
      <div className="mt-2">
        <AnimatePresence initial={false}>
          {cards.map((x) => (
            <motion.div key={x.id} {...fold} style={{ overflow: "hidden" }}>
              <div className="pb-2">
                <div className="ui-card flex flex-wrap items-center gap-3 px-3.5 py-3">
                  <TagIcon size={18} className="text-muted-foreground" aria-hidden />
                  <AnimatePresence initial={false} mode="popLayout">
                    {x.state === "active" ? (
                      <motion.div key="body" className="flex min-w-0 flex-[1_1_280px] flex-wrap items-center gap-3" {...fold}>
                        <div className="min-w-0 flex-[1_1_280px]">
                          <div className="flex flex-wrap items-center gap-2">
                            <span className="font-medium">{x.title}</span>
                            <Chip>
                              <ClockIcon size={12} aria-hidden />
                              {x.expires_label}
                            </Chip>
                          </div>
                          <p className="m-0 mt-[3px] leading-[1.45] text-muted-foreground">{x.context}</p>
                          <div className="mt-1">
                            <Who persona={x.persona} label={`Shopper · ${x.from_label}`} wrap />
                          </div>
                        </div>
                        <div className="flex flex-[0_1_auto] flex-wrap gap-1.5 max-sm:flex-[1_1_100%]">
                          {x.link && (
                            <Button variant="primary" nativeButton={false} render={<a href={x.link} target="_blank" rel="noopener noreferrer" />}>
                              Open offer
                            </Button>
                          )}
                          <Button variant="ghost" disabled={dismiss.isPending} onClick={() => dismiss.mutate(x.id)}>
                            Not now
                          </Button>
                        </div>
                      </motion.div>
                    ) : (
                      <motion.div key="ack" className="flex min-w-0 flex-[1_1_280px] items-start gap-2.5" {...fold} role="status">
                        <div className="flex-1 leading-[1.45]">
                          <div className="font-medium">Hidden</div>
                          <div className="text-[12.5px] text-muted-foreground">{x.after_text.replace(/\.$/, "")}; it won’t be offered again.</div>
                        </div>
                        <Button variant="link" disabled={restore.isPending} onClick={() => restore.mutate(x.id)}>
                          Undo
                        </Button>
                      </motion.div>
                    )}
                  </AnimatePresence>
                </div>
              </div>
            </motion.div>
          ))}
        </AnimatePresence>
        {goneLine(expired, (n) => `${n} suggestion${n > 1 ? "s" : ""} expired ${fmtDay(expired[0]!.expires_at, clock)} without asking you.`)}
        {goneLine(hidden, (n) => `You hid ${n} suggestion${n > 1 ? "s" : ""}.`)}
        {suggestions.length === 0 && (
          <div className="text-[12.5px] leading-normal text-muted-foreground">Nothing right now. Offers from your watches show up here and leave on their own.</div>
        )}
      </div>
    </section>
  );
}

// ---------- Timeline and done ----------

function Timeline({ activities, clock }: { activities: Activity[]; clock?: Clock }) {
  const [routine, setRoutine] = useState(false);
  const sorted = [...activities].sort((a, b) => b.at.localeCompare(a.at));
  const rows = sorted.filter((e) => routine || !e.routine);
  const routineN = activities.filter((e) => e.routine).length;
  const isNew = useArrivals(activities.map((e) => e.id));
  const sameDay = clock ? activities.every((e) => dayKey(e.at, clock) === dayKey(clock.now, clock)) : true;
  return (
    <section>
      <SectionLabel>
        {sameDay ? "Today so far" : "This week"}
        {routineN > 0 && (
          <Button variant="ghost" size="compact" className="ml-auto min-h-6 px-1.5 py-0.5 text-[11.5px] tracking-normal normal-case" onClick={() => setRoutine(!routine)}>
            {routine ? "Hide routine" : `Show routine (${routineN})`}
          </Button>
        )}
      </SectionLabel>
      <div className="mt-1.5 flex flex-col">
        {rows.map((e, i) => (
          <div
            key={e.id}
            className={cn("grid grid-cols-[62px_16px_minmax(0,1fr)] gap-2 border-t border-border py-[7px]", i === 0 && "border-t-0", e.routine && "opacity-[.78]", isNew(e.id) && "rise-in")}
          >
            <span className="num pt-px font-mono text-[11px] text-muted-foreground">{fmtTime(e.at, clock)}</span>
            <Icon
              name={e.icon}
              className={cn("mt-0.5", e.routine ? "text-muted-foreground" : e.icon === "alert" || e.icon === "question" ? "text-warn" : "text-foreground")}
            />
            <div className="min-w-0 text-[12.5px] leading-[1.45]">
              <div>{e.text}</div>
              <div className="mt-0.5 flex flex-wrap items-center gap-2">
                <Who actor={e.actor} />
                {e.routine && <span className="text-[11px] text-muted-foreground">activity · no task</span>}
                {e.item_id && (
                  <a className="text-[11.5px]" href={`#/work/${encodeURIComponent(e.item_id)}`}>
                    Open
                  </a>
                )}
              </div>
            </div>
          </div>
        ))}
        {rows.length === 0 && (
          <div className="py-1.5 text-[12.5px] leading-normal text-muted-foreground">
            {activities.length === 0 ? "Nothing has happened yet today." : "Quiet so far. Routine checks are hidden; Show routine lists them."}
          </div>
        )}
      </div>
    </section>
  );
}

function DoneRecently({ items }: { items: WorkItem[] }) {
  const done = items.filter((it) => it.group === "done").sort((a, b) => b.updated_at.localeCompare(a.updated_at)).slice(0, 4);
  return (
    <section>
      <SectionLabel>Done recently</SectionLabel>
      <div className="mt-1.5 flex flex-col">
        {done.map((it) => (
          <button key={it.id} type="button" className="rowb px-0 py-2 text-[12.5px]" onClick={open(it.id)}>
            <CheckIcon size={14} className="text-ok" aria-hidden />
            <span className="min-w-0 flex-1 text-muted-foreground">{it.title}</span>
            <span className="text-[11.5px] whitespace-nowrap text-muted-foreground">{it.when_label}</span>
          </button>
        ))}
        {done.length === 0 && <div className="py-1.5 text-[12.5px] text-muted-foreground">Nothing finished this week yet.</div>}
      </div>
      <a className="mt-2 inline-block text-[12.5px]" href="#/work?tab=done">
        All done work
      </a>
    </section>
  );
}

// ---------- the screen ----------

/**
 * Home is the state of the owner's life admin, in a fixed, domain-free order: what needs them,
 * what couldn't be checked, what the team handles, what is worth a look. A list, not a board:
 * the only grouping that matters here is who has the next move.
 */
export function TodayScreen() {
  const clock = useClock();
  const today = useToday();
  const decisions = useDecisions();
  const sources = useSources();
  const items = useWorkItems();
  const suggestions = useSuggestions();
  const activities = useActivities();

  if (!today.data || !decisions.data || !sources.data || !items.data || !suggestions.data || !activities.data) {
    return (
      <div className="flex flex-col gap-3" aria-busy="true">
        <Skeleton className="h-8 w-64" />
        <Skeleton className="h-4 w-96 max-w-full" />
        <Skeleton className="mt-4 h-32 w-full" />
        <Skeleton className="h-32 w-full" />
      </div>
    );
  }
  const t = today.data;
  const summary = `${t.needs_count ? `${t.needs_count} ${t.needs_count > 1 ? "things need you" : "thing needs you"}` : "Nothing needs you"}. ${t.team_count ? `The team is handling ${t.team_count}.` : "The team has nothing in progress."} ${t.bad_sources ? `${t.bad_sources} source${t.bad_sources > 1 ? "s" : ""} couldn’t be checked.` : "Every source was checked."}`;

  return (
    <div className="flex flex-wrap items-start gap-7">
      <div className="flex min-w-0 flex-[999_1_460px] flex-col">
        <PageTitle lead={summary} className="mb-6">
          {t.day_title}
        </PageTitle>
        <NeedsYou decisions={decisions.data} />
        <SourceProblems sources={sources.data} clock={clock.data} />
        <TeamHandling items={items.data} sources={sources.data} clock={clock.data} />
        <WorthALook suggestions={suggestions.data} clock={clock.data} />
      </div>
      <div className="flex min-w-0 flex-[1_1_260px] flex-col gap-6">
        <Timeline activities={activities.data} clock={clock.data} />
        <DoneRecently items={items.data} />
      </div>
    </div>
  );
}
