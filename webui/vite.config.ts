/// <reference types="vitest/config" />
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// The session server the dev build talks to. Defaults to a scratch server:
//   XDG_DATA_HOME=/tmp/opencode/withnav-webui-data nav serve --bind 127.0.0.1:7311
const target = process.env.WITHNAV_SERVER ?? "http://127.0.0.1:7311";
// The owner token of that server: the page Vite serves has none.
const token = process.env.WITHNAV_TOKEN;

export default defineConfig({
  base: "/",
  plugins: [react()],
  build: {
    outDir: "dist",
    emptyOutDir: true,
    assetsDir: "assets",
    sourcemap: false,
    // One chunk is fine for a local app served from loopback; markdown + React dominate it.
    chunkSizeWarningLimit: 700,
  },
  server: {
    port: 5173,
    strictPort: true,
    proxy: {
      // SSE streams through untouched: http-proxy pipes the body as it comes.
      // The server answers only its own address and its owner: the proxy presents the dev page as
      // both. A request from another site gets no token, so it is refused: it names its origin, or,
      // for an image or a `no-cors` GET that sends none, the browser says so in `Sec-Fetch-Site`.
      "/v1": {
        target,
        changeOrigin: true,
        ws: false,
        configure: (proxy) =>
          proxy.on("proxyReq", (request, incoming) => {
            const { origin, host } = incoming.headers;
            const site = incoming.headers["sec-fetch-site"] ?? "same-origin";
            if (origin && origin !== `http://${host}`) return;
            if (site !== "same-origin" && site !== "none") return;
            request.setHeader("origin", target);
            if (token) request.setHeader("authorization", `Bearer ${token}`);
          }),
      },
    },
  },
  test: {
    environment: "node",
    include: ["src/**/*.test.{ts,tsx}"],
  },
});
