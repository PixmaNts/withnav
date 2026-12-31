// A subagent's whole transcript, over the conversation that started it: read-only, its authorisations
// are answered there. Stopping it or taking it up again is confirmed.

import { ArrowLeft } from "@phosphor-icons/react";
import { useState } from "react";
import { api } from "../api/client";
import { useSessionSummary } from "../api/queries";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { ImageProvider } from "../components/ImageScope";
import { Transcript } from "../components/Transcript";
import type { SessionView } from "../session/reducer";
import { useSessionStream } from "../session/useSessionStream";

const ACTIONS = {
  stop: { button: "Stop", confirm: "Stop subagent", lead: "Its work stops here; what it has written is kept." },
  continue: { button: "Continue", confirm: "Continue subagent", lead: "It takes its task up again." },
};

export function Subagent({ id, parentId, parent, onBack }: { id: string; parentId: string; parent: SessionView; onBack: () => void }) {
  const summary = useSessionSummary(id);
  const stopped = summary.data?.actor_state === "stopped";
  const stream = useSessionStream(id, { ready: !!summary.data, once: stopped });
  const child = parent.children[id];
  const running = child ? child.status === "running" || child.status === "doubt" : !!summary.data && !stopped;
  const { pause } = stream.view;
  const [asking, setAsking] = useState<keyof typeof ACTIONS | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const act = async (action: keyof typeof ACTIONS) => {
    setBusy(true);
    setError(null);
    try {
      await (action === "stop" ? api.stop(id) : api.continueChild(parentId, id, pause?.token));
      setAsking(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
    setBusy(false);
  };

  return (
    <section className="vsc-sub" aria-label="Subagent" onKeyDown={(e) => e.key === "Escape" && !asking && onBack()}>
      <div className="vsc-sub-head">
        <button type="button" className="btn ghost" autoFocus onClick={onBack}><ArrowLeft size={13} aria-hidden /> Back</button>
        <span>{child?.agent ?? summary.data?.agent ?? "subagent"} · {child?.status ?? (stopped ? "stopped" : "running")}</span>
        {(pause || child?.status === "doubt") && <button type="button" className="btn" onClick={() => setAsking("continue")}>Continue</button>}
        {(running || pause) && <button type="button" className="btn ghost" onClick={() => setAsking("stop")}>Stop</button>}
      </div>
      {stream.error && <div className="notice error" role="status">{stream.error}</div>}
      <ImageProvider sessionId={id}>
        <Transcript view={stream.view} agent={summary.data?.agent} onAnswer={async () => {}} readOnly />
      </ImageProvider>
      {asking && (
        <ConfirmDialog title={ACTIONS[asking].confirm} icon={null} danger={asking === "stop"} busy={busy} error={error} confirmLabel={ACTIONS[asking].confirm} onDismiss={() => setAsking(null)} onConfirm={() => void act(asking)}>
          <p className="confirm-lead">{ACTIONS[asking].lead}</p>
        </ConfirmDialog>
      )}
    </section>
  );
}
