import { describe, expect, it } from "vitest";
import { fmtDay, fmtTime, midTruncate } from "./format";

const clock = { now: "2026-12-01T09:20:00+01:00", time_zone: "Europe/Paris" };

describe("fmtTime", () => {
  it("shows only the time today, the weekday this week, the date further back", () => {
    expect(fmtTime("2026-12-01T03:12:00+01:00", clock)).toBe("03:12");
    expect(fmtTime("2026-11-28T18:21:00+01:00", clock)).toBe("Sat 18:21");
    expect(fmtTime("2026-11-18T19:02:00+01:00", clock)).toBe("Wed 18 Nov 19:02");
  });
  it("formats in the assistant's time zone, not the browser's", () => {
    expect(fmtTime("2026-12-01T02:12:00Z", clock)).toBe("03:12");
  });
  it("names a day for expiry lines", () => {
    expect(fmtDay("2026-12-03T23:59:00+01:00", clock)).toBe("Thu 3 Dec");
  });
});

describe("midTruncate", () => {
  it("keeps the start and the extension of a long file name", () => {
    const long = "Facture_Periscolaire_Novembre_2026_FAC-2026-11-PERI-000412_JEAN-JAURES_ELEMENTAIRE_definitif(1).pdf";
    const short = midTruncate(long, 48);
    expect(short.length).toBe(48);
    expect(short.endsWith("finitif(1).pdf")).toBe(true);
    expect(short.startsWith("Facture_Periscolaire")).toBe(true);
    expect(midTruncate("facture.pdf", 48)).toBe("facture.pdf");
  });
});
