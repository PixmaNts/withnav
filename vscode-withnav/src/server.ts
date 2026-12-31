// The session server `nav lsp` announces. This module alone holds its address and its token.
import type { ServerInfoParams } from "./protocol";

const WAIT_MS = 30_000;

export class Server {
  private info: ServerInfoParams | undefined;
  private readonly waiting = new Set<() => void>();

  /** True when a server already known was replaced by another one: nav restarted. */
  setServerInfo(info: ServerInfoParams): boolean {
    const replaced = !!this.info && !sameServer(this.info, info);
    this.info = info;
    for (const wake of [...this.waiting]) wake();
    return replaced;
  }

  /** Resolves once nav has announced its server; rejects after 30 s or when `signal` aborts. */
  ready(signal?: AbortSignal): Promise<ServerInfoParams> {
    if (signal?.aborted) return Promise.reject(signal.reason);
    if (this.info) return Promise.resolve(this.info);
    return new Promise((resolve, reject) => {
      const finish = () => {
        this.waiting.delete(wake);
        clearTimeout(deadline);
        signal?.removeEventListener("abort", cancel);
      };
      const wake = () => { finish(); resolve(this.info!); };
      const cancel = () => { finish(); reject(signal!.reason); };
      const deadline = setTimeout(() => { finish(); reject(new Error("WithNav's language server is not running")); }, WAIT_MS);
      this.waiting.add(wake);
      signal?.addEventListener("abort", cancel, { once: true });
    });
  }

  /** `path` on the server, with its token. An address elsewhere is refused. */
  async request(path: string, init: RequestInit = {}, signal?: AbortSignal): Promise<Response> {
    const info = await this.ready(signal);
    const base = `http://127.0.0.1:${info.port}`;
    const url = new URL(path, base);
    if (url.origin !== base) throw new Error(`Not the WithNav server: ${path}`);
    const headers = new Headers(init.headers);
    headers.set("authorization", `Bearer ${info.token}`);
    const response = await fetch(url, { ...init, headers, signal, redirect: "error" });
    if (!sameServer(info, this.info!)) throw new Error("WithNav restarted; try again");
    return response;
  }
}

const sameServer = (a: ServerInfoParams, b: ServerInfoParams): boolean => a.port === b.port && a.token === b.token;
