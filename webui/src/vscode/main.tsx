import "../theme/theme.css";
import "../styles.css";
import "./vscode.css";

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createRoot } from "react-dom/client";
import { bridgedFetch } from "./bridge";
import { Panel } from "./Panel";

window.fetch = bridgedFetch;

// VS Code's own colours come from vscode.css; nav's theme of the same darkness gives the rest (the agents' colours).
const followTheme = () => {
  const kind = document.body.classList;
  const light = kind.contains("vscode-light") || kind.contains("vscode-high-contrast-light");
  document.documentElement.dataset.theme = light ? "tide-light" : "tide-dark";
  document.documentElement.style.colorScheme = light ? "light" : "dark";
};
followTheme();
new MutationObserver(followTheme).observe(document.body, { attributeFilter: ["class"] });

// No retry: the host already waits for nav, and says what failed.
const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });

createRoot(document.getElementById("root")!).render(
  <QueryClientProvider client={queryClient}>
    <Panel />
  </QueryClientProvider>,
);
