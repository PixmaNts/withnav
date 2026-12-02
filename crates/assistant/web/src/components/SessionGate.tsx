import { useEffect, useState, type ReactNode } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { LinkIcon } from "@phosphor-icons/react";
import { api } from "@/api/client";
import { ApiError } from "@/api/http";
import { Button } from "@/components/ui/button";
import { Mark } from "@/components/Shell";

type Gate = "checking" | "paired" | "unpaired" | "offline";

/**
 * The pairing code arrives in the link's fragment (`/#pair=<code>`), which the browser never
 * sends to the server. Read it once and take it out of the address bar and history before
 * anything else renders, so a reload or a shared screenshot cannot replay it.
 */
function takePairingCode(): string | null {
  const match = /(?:^#|&)pair=([^&]+)/.exec(window.location.hash);
  if (!match) return null;
  history.replaceState(null, "", `${window.location.pathname}${window.location.search}#/today`);
  return decodeURIComponent(match[1]!);
}

/** Shows the app once this browser holds a session; otherwise asks for a pairing code. */
export function SessionGate({ children }: { children: ReactNode }) {
  const session = api.session;
  const qc = useQueryClient();
  const [gate, setGate] = useState<Gate>(session ? "checking" : "paired");
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!session) return;
    let live = true;
    const code = takePairingCode();
    const settle = (g: Gate) => live && setGate(g);
    (async () => {
      if (code) {
        try {
          await session.pair(code);
        } catch (e) {
          if (live) setError(e instanceof ApiError && e.status === 403 ? "That pairing link was already used or has expired. Run assistant pair again." : "Pairing failed. Is the assistant running?");
        }
      }
      try {
        settle(await session.check());
      } catch {
        settle("offline");
      }
    })();
    const off = session.onUnauthorized(() => {
      qc.clear();
      settle("unpaired");
    });
    return () => {
      live = false;
      off();
    };
  }, [session, qc]);

  if (gate === "paired") return <>{children}</>;
  if (gate === "checking") return null;
  return <PairScreen offline={gate === "offline"} error={error} onPaired={() => setGate("paired")} onError={setError} />;
}

function PairScreen({ offline, error, onPaired, onError }: { offline: boolean; error: string | null; onPaired: () => void; onError: (e: string | null) => void }) {
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!code.trim()) return;
    setBusy(true);
    onError(null);
    try {
      await api.session!.pair(code);
      onPaired();
    } catch (err) {
      onError(err instanceof ApiError && err.status === 403 ? "That code was already used or has expired." : "Pairing failed. Is the assistant running?");
    } finally {
      setBusy(false);
    }
  };
  return (
    <main className="flex min-h-dvh items-center justify-center px-4">
      <form onSubmit={submit} className="ui-card flex w-full max-w-[420px] flex-col gap-3 p-5">
        <div className="flex items-center gap-2.5">
          <Mark size={22} />
          <h1 className="disp m-0 text-[20px] font-semibold">Pair this browser</h1>
        </div>
        {offline ? (
          <p className="m-0 leading-normal text-muted-foreground">The assistant didn’t answer. Check that it is running, then reload.</p>
        ) : (
          <>
            <p className="m-0 leading-normal text-muted-foreground">
              On the assistant’s machine, run <code className="font-mono text-[12.5px] text-foreground">assistant pair</code> and open the link it prints, or paste the code here. A code works once, for five minutes.
            </p>
            <label className="flex flex-col gap-1 text-[12.5px] text-muted-foreground">
              Pairing code or link
              <input
                className="h-9 rounded-md border border-border bg-transparent px-2.5 font-mono text-[13px] text-foreground outline-none focus-visible:border-[var(--ac)]"
                value={code}
                onChange={(e) => setCode(e.target.value)}
                autoComplete="off"
                spellCheck={false}
                autoFocus
              />
            </label>
            <Button type="submit" variant="primary" disabled={busy || !code.trim()}>
              <LinkIcon aria-hidden />
              Pair
            </Button>
          </>
        )}
        {error && (
          <div className="text-[12.5px] text-bad" role="alert">
            {error}
          </div>
        )}
      </form>
    </main>
  );
}
