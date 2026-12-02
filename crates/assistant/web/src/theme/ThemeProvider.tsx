import { createContext, useContext, useEffect, useLayoutEffect, useState } from "react";
import { applyTheme, loadTheme, resolveMode, saveTheme, type Mode, type ThemeChoice } from "./theme";

interface ThemeState {
  choice: ThemeChoice;
  mode: Mode;
  setChoice: (c: ThemeChoice) => void;
}

const Ctx = createContext<ThemeState | null>(null);

export function ThemeProvider({ children }: { children: React.ReactNode }) {
  const [choice, setChoiceState] = useState<ThemeChoice>(loadTheme);
  const [osDark, setOsDark] = useState(() => window.matchMedia?.("(prefers-color-scheme: dark)").matches ?? false);
  const mode = choice.mode ?? (osDark ? "dark" : "light");

  useEffect(() => {
    const m = window.matchMedia?.("(prefers-color-scheme: dark)");
    if (!m) return;
    const on = () => setOsDark(m.matches);
    m.addEventListener("change", on);
    return () => m.removeEventListener("change", on);
  }, []);

  useLayoutEffect(() => applyTheme(choice.family, mode), [choice.family, mode]);

  const setChoice = (c: ThemeChoice) => {
    setChoiceState(c);
    saveTheme(c);
  };
  return <Ctx.Provider value={{ choice, mode, setChoice }}>{children}</Ctx.Provider>;
}

export function useTheme(): ThemeState {
  const v = useContext(Ctx);
  if (!v) return { choice: { family: "moss", mode: "light" }, mode: resolveMode({ family: "moss", mode: "light" }), setChoice: () => {} };
  return v;
}
