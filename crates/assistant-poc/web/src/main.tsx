import "@fontsource/ibm-plex-sans/latin-400.css"
import "@fontsource/ibm-plex-sans/latin-ext-400.css"
import "@fontsource/ibm-plex-sans/latin-500.css"
import "@fontsource/ibm-plex-sans/latin-ext-500.css"
import "@fontsource/ibm-plex-sans/latin-600.css"
import "@fontsource/ibm-plex-sans/latin-ext-600.css"
import "@fontsource/bricolage-grotesque/latin-600.css"
import "@fontsource/bricolage-grotesque/latin-ext-600.css"
import "@fontsource/jetbrains-mono/latin-400.css"
import "@fontsource/jetbrains-mono/latin-ext-400.css"
import "./styles/index.css"
import "./styles/app.css"
import { StrictMode } from "react"
import { createRoot } from "react-dom/client"
import { App } from "./app"

// Moss light or dark, following the system setting live (index.html sets it once before the first paint).
const dark = matchMedia("(prefers-color-scheme: dark)")
const applyTheme = () => {
  document.documentElement.dataset.theme = dark.matches ? "moss-dark" : "moss-light"
  document.documentElement.style.colorScheme = dark.matches ? "dark" : "light"
}
applyTheme()
dark.addEventListener("change", applyTheme)

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
)
