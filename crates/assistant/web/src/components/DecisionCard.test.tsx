import { afterEach, describe, expect, it } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { api } from "@/api/client";
import { useDecisions, useLiveUpdates } from "@/api/queries";
import { DecisionCard } from "./DecisionCard";

function Card({ id }: { id: string }) {
  useLiveUpdates();
  const d = useDecisions().data?.find((x) => x.id === id);
  return d ? <DecisionCard decision={d} /> : null;
}

function mount(id: string) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <Card id={id} />
    </QueryClientProvider>,
  );
}

afterEach(cleanup);

describe("DecisionCard", () => {
  it("answers in one gesture, acknowledges in the card, and can be undone", async () => {
    await api.dev!.simulate("reset");
    mount("pay");
    fireEvent.click(await screen.findByRole("button", { name: "Mark paid" }));
    expect(await screen.findByRole("status")).toHaveProperty("textContent", expect.stringContaining("Marked paid"));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Mark paid" })).toBeNull());
    fireEvent.click(screen.getByRole("button", { name: "Undo" }));
    expect(await screen.findByRole("button", { name: "Mark paid" })).toBeTruthy();
  });

  it("shows an answer given in Telegram with its origin, and no dead button", async () => {
    await api.dev!.simulate("reset");
    mount("repair");
    expect(await screen.findByRole("button", { name: "Approve" })).toBeTruthy();
    await act(() => api.dev!.simulate("telegram_answer"));
    expect(await screen.findByText("Approved in Telegram")).toBeTruthy();
    await waitFor(() => expect(screen.queryByRole("button", { name: "Approve" })).toBeNull());
  });

  it("shows why a withdrawn question needs nothing", async () => {
    await api.dev!.simulate("reset");
    mount("repair");
    await screen.findByRole("button", { name: "Approve" });
    await act(() => api.dev!.simulate("service_recovers"));
    expect(await screen.findByText("Withdrawn — recovered without intervention")).toBeTruthy();
    expect(screen.getByText("Withdrawn")).toBeTruthy();
  });
});
