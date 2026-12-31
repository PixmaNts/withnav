import "../theme/theme.css";
import "../styles.css";
import "./vscode.css";

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createRoot } from "react-dom/client";
import { HttpError } from "../api/errors";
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

// As nav web: a 4xx will not get better by asking again, an error right after a restart of nav may.
const queryClient = new QueryClient({
  defaultOptions: { queries: { retry: (count, error) => !(error instanceof HttpError && error.status >= 400 && error.status < 500) && count < 2 } },
});

createRoot(document.getElementById("root")!).render(
  <QueryClientProvider client={queryClient}>
    <Panel />
  </QueryClientProvider>,
);
