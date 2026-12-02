import type { Tone, WorkGroup } from "@/api/types";

/** Work rows read top to bottom by who has the next move; done work goes last. */
export const GROUP_ORDER: Record<WorkGroup, number> = { you: 0, team: 1, outside: 2, watching: 3, done: 4 };

/** Status chip colours: accent when it needs the owner, green when done, plain otherwise. */
export const TONE_CLASS: Record<Tone, string> = {
  accent: "text-at border-[color-mix(in_srgb,var(--ac)_50%,transparent)]",
  ok: "text-ok",
  neutral: "",
  warn: "text-warn",
  bad: "text-bad",
};
