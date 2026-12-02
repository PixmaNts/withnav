// Times as the owner reads them, relative to the assistant's clock: "09:23" today, "Wed 09:41"
// this week, "Fri 28 Nov 18:21" further back. Formatted in the assistant's time zone, so the
// labels do not depend on where the browser runs.

import type { Clock } from "@/api/types";

function parts(iso: string, tz: string) {
  const d = new Date(iso);
  const f = new Intl.DateTimeFormat("en-GB", { timeZone: tz, weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit", hourCycle: "h23", year: "numeric" });
  const p = Object.fromEntries(f.formatToParts(d).map((x) => [x.type, x.value]));
  return { wd: p.weekday ?? "", day: p.day ?? "", mon: p.month ?? "", time: `${p.hour}:${p.minute}`, ymd: `${p.year}-${p.month}-${p.day}`, t: d.getTime() };
}

const DAY = 86_400_000;

export function fmtTime(iso: string | null | undefined, clock: Clock | undefined): string {
  if (!iso) return "";
  const tz = clock?.time_zone ?? "Europe/Paris";
  const p = parts(iso, tz);
  if (!clock) return `${p.wd} ${p.day} ${p.mon} ${p.time}`;
  const n = parts(clock.now, tz);
  if (p.ymd === n.ymd) return p.time;
  if (Math.abs(n.t - p.t) < 6 * DAY) return `${p.wd} ${p.time}`;
  return `${p.wd} ${p.day} ${p.mon} ${p.time}`;
}

/** "Thu 3 Dec", for expiry lines. */
export function fmtDay(iso: string, clock: Clock | undefined): string {
  const p = parts(iso, clock?.time_zone ?? "Europe/Paris");
  return `${p.wd} ${p.day} ${p.mon}`;
}

/** The day part of a time, to drop it from the next row of a list when it repeats. */
export function dayKey(iso: string, clock: Clock | undefined): string {
  return parts(iso, clock?.time_zone ?? "Europe/Paris").ymd;
}

/** Keeps the start and the extension: "Facture_Periscolaire_Nove…definitif(1).pdf". */
export function midTruncate(t: string, n: number): string {
  return t.length <= n ? t : `${t.slice(0, n - 15)}…${t.slice(-14)}`;
}
