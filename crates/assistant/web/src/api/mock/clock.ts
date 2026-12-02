// The mock's simulated clock: Tuesday 1 December 2026 from 09:20, three minutes per action; the
// "+3 days" event jumps to Friday 4 December, 08:05. Europe/Paris is UTC+1 in December.

export const TIME_ZONE = "Europe/Paris";

export type Day = 1 | 4;

const DATES: Record<number, string> = {
  18: "2026-11-18", 24: "2026-11-24", 25: "2026-11-25", 26: "2026-11-26", 27: "2026-11-27", 28: "2026-11-28",
  29: "2026-11-29", 30: "2026-11-30", 1: "2026-12-01", 2: "2026-12-02", 3: "2026-12-03", 4: "2026-12-04",
};

/** ISO time on a mock date: `at(1, "03:12")` is Tue 1 Dec, 03:12. Days above 4 are November. */
export function at(day: number, hm: string): string {
  const date = DATES[day];
  if (!date) throw new Error(`mock clock: no date for day ${day}`);
  return `${date}T${hm}:00+01:00`;
}

/** The clock after `tick` actions on `day`. */
export function stamp(day: Day, tick: number): string {
  const m = (day === 1 ? 560 : 485) + tick * 3;
  const hm = `${String(Math.floor(m / 60)).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`;
  return at(day, hm);
}

/** "09:23", for prose that quotes a time of the current day. */
export function hm(iso: string): string {
  return iso.slice(11, 16);
}

const WD = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MO = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** "Tue 1 Dec", for prose. */
export function dayShort(iso: string): string {
  const [y, m, d] = iso.slice(0, 10).split("-").map(Number) as [number, number, number];
  const wd = new Date(Date.UTC(y, m - 1, d)).getUTCDay();
  return `${WD[wd]} ${d} ${MO[m - 1]}`;
}
