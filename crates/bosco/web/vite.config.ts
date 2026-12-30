import react from "@vitejs/plugin-react"
import tailwindcss from "@tailwindcss/vite"
import { fileURLToPath } from "node:url"
import { defineConfig } from "vite"
import { viteSingleFile } from "vite-plugin-singlefile"

const webui = fileURLToPath(new URL("../../../webui/src", import.meta.url))

// The Rust server embeds dist-single/index.html with include_str!, so every build is one self-contained file:
// scripts, styles and fonts inlined, nothing fetched besides the /api/ routes.
//
// The Conversation tab is nav web's chat, built from webui/src through its one transport-neutral entry
// (@withnav/chat). Its packages resolve here, once: a second React or React Query copy would split hooks and
// contexts between the two trees.
export default defineConfig({
  base: "./",
  plugins: [react(), tailwindcss(), viteSingleFile()],
  resolve: {
    alias: [
      { find: "@", replacement: fileURLToPath(new URL("./src", import.meta.url)) },
      { find: /^@withnav\/chat$/, replacement: `${webui}/chat.ts` },
      // nav's stylesheet, imported `?inline` into the Conversation tab's shadow root.
      { find: /^@withnav\/chat-styles(?=\?|$)/, replacement: `${webui}/styles.css` },
    ],
    dedupe: ["react", "react-dom", "@tanstack/react-query", "@phosphor-icons/react", "react-markdown", "remark-gfm"],
  },
  server: { fs: { allow: [".", webui] } },
  build: { outDir: "dist-single", emptyOutDir: true, assetsInlineLimit: 100_000_000 },
})
