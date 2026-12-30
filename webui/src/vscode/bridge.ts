// The webview's transport: it cannot reach the server itself (another origin, and it must not hold the
// token), so its `fetch` is carried to the extension host, which adds the token and streams the answer back.

declare function acquireVsCodeApi(): {
  postMessage(message: unknown): void;
  /** What VS Code keeps of the page across reloads. */
  getState(): Kept | undefined;
  setState(state: Kept): void;
};
export const vscode = acquireVsCodeApi();

interface Kept {
  /** The list beside a wide conversation. */
  list?: boolean;
  /** The editor's state goes with each message. */
  attach?: boolean;
}
export const keep = (change: Kept) => vscode.setState({ ...vscode.getState(), ...change });

interface Call {
  head: (response: Response) => void;
  fail: (error: Error) => void;
  body?: ReadableStreamDefaultController<Uint8Array>;
}

const calls = new Map<number, Call>();
let last = 0;

/** The page gave the call up: the host drops its connection too. */
function abandon(id: number): Call | undefined {
  const call = calls.get(id);
  if (calls.delete(id)) vscode.postMessage({ type: "abort", id });
  return call;
}

window.addEventListener("message", ({ data }) => {
  const call = calls.get(data?.id);
  if (!call) return;
  if (data.type === "head") {
    const body = [204, 205, 304].includes(data.status)
      ? null
      : new ReadableStream<Uint8Array>({ start: (controller) => void (call.body = controller), cancel: () => void abandon(data.id) });
    call.head(new Response(body, { status: data.status, headers: data.headers }));
  } else if (data.type === "chunk") call.body?.enqueue(data.data);
  else if (data.type === "end") {
    calls.delete(data.id);
    call.body?.close();
  } else {
    calls.delete(data.id);
    const error = new Error(data.message);
    call.body?.error(error);
    call.fail(error);
  }
});

export async function bridgedFetch(input: RequestInfo | URL, init: RequestInit = {}): Promise<Response> {
  const body = init.body instanceof Blob ? new Uint8Array(await init.body.arrayBuffer()) : init.body;
  init.signal?.throwIfAborted();
  const id = ++last;
  return new Promise((head, fail) => {
    calls.set(id, { head, fail });
    init.signal?.addEventListener("abort", () => {
      const call = abandon(id);
      const error = new DOMException("aborted", "AbortError");
      call?.body?.error(error);
      call?.fail(error);
    });
    vscode.postMessage({ type: "fetch", id, url: String(input), method: init.method ?? "GET", headers: [...new Headers(init.headers)], body });
  });
}
