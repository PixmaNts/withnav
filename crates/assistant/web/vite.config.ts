/// <reference types="vitest/config" />
import path from "node:path";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

// Built into `dist/`, which the `assistant` binary embeds and serves, the same way `nav web`
// embeds `webui/dist`. Routes are hash routes, so the server needs no fallback rule.
export default defineConfig(({ command }) => ({
  base: "./",
  // The in-memory demo household: `npm run dev` and the tests use it unless VITE_API=http; a build
  // leaves it out entirely (and the development bar with it) unless VITE_API=mock.
  define: {
    __ASSISTANT_MOCK__: JSON.stringify(command === "serve" ? process.env.VITE_API !== "http" : process.env.VITE_API === "mock"),
  },
  plugins: [react(), tailwindcss()],
  resolve: { alias: { "@": path.resolve(import.meta.dirname, "src") } },
  build: {
    outDir: "dist",
    emptyOutDir: true,
    assetsDir: "assets",
    sourcemap: false,
    chunkSizeWarningLimit: 900,
  },
  // `VITE_API=http npm run dev` talks to a local `assistant serve` through this proxy. The Host
  // header is kept, so the server's same-origin check sees the page's own origin.
  server: {
    port: 5183,
    strictPort: true,
    proxy: { "/v1": { target: process.env.ASSISTANT_URL ?? "http://127.0.0.1:8711", changeOrigin: false } },
  },
  test: {
    environment: "jsdom",
    include: ["src/**/*.test.{ts,tsx}"],
    setupFiles: ["src/test/setup.ts"],
  },
}));
