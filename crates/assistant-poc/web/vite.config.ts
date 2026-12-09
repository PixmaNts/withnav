import react from "@vitejs/plugin-react"
import tailwindcss from "@tailwindcss/vite"
import { fileURLToPath } from "node:url"
import { defineConfig } from "vite"
import { viteSingleFile } from "vite-plugin-singlefile"

// The Rust server embeds dist-single/index.html with include_str!, so every build is one self-contained file:
// scripts, styles and fonts inlined, nothing fetched besides the /api/ routes.
export default defineConfig({
  base: "./",
  plugins: [react(), tailwindcss(), viteSingleFile()],
  resolve: { alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) } },
  build: { outDir: "dist-single", emptyOutDir: true, assetsInlineLimit: 100_000_000 },
})
