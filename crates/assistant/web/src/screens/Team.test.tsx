import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { TeamScreen } from "./Team";

const state = vi.hoisted(() => ({ channel: {} as Record<string, unknown> }));
vi.mock("@/api/client", () => ({ api: { telegram: () => {}, features: { channels: true } } }));
vi.mock("@/api/queries", () => ({
  useClock: () => ({}), useConversations: () => ({}), usePersonas: () => ({}),
  useRouted: () => ({}), useRoutes: () => ({}), useTelegram: () => state.channel,
}));

describe("Telegram channels", () => {
  it("shows recorded intents and honest health limitations", () => {
    state.channel = { data: { enabled: true, health: { status: "ok", last_poll_at: null, gap_at: 120, retry_at: 0, failed_deliveries: 0, ambiguous_sends: 0, repair_needed: [], unattributed_repairs_omitted: true }, routes: [{ topic_id: 1, persona_id: "coordinator" }], history: [{ id: 1, topic_id: 1, persona_id: null, recorded_at: null, kind: "notification", delivery_state: "done", done_outcome: "retired", decision_status: null, answered_via: null }] } };
    render(<TeamScreen />);
    expect(screen.getByText("Recorded delivery intents")).toBeTruthy();
    expect(screen.getByText(/Time unknown · Persona unknown → General/)).toBeTruthy();
    expect(screen.getByText(/Notification · done \(retired\)/)).toBeTruthy();
    expect(screen.getByText(/Polling state is not tied/)).toBeTruthy();
    expect(screen.getByText(/Repairs without owner attribution/)).toBeTruthy();
    expect(screen.getByText(/Conversations from Telegram and Ask aren’t reported/)).toBeTruthy();
  });

  it("distinguishes disabled, no data and load failure", () => {
    state.channel = { data: { enabled: false, health: { status: "disabled", last_poll_at: null, gap_at: null, retry_at: null, failed_deliveries: null, ambiguous_sends: null, repair_needed: [], unattributed_repairs_omitted: true }, routes: [], history: [] } };
    const view = render(<TeamScreen />);
    expect(screen.getByText(/Telegram disabled/)).toBeTruthy();
    expect(screen.getByText(/No recorded delivery intents/)).toBeTruthy();
    state.channel = { isError: true };
    view.rerender(<TeamScreen />);
    expect(screen.getByText(/Could not load Telegram status/)).toBeTruthy();
    expect(screen.getByText(/Could not load routing history/)).toBeTruthy();
  });
});
