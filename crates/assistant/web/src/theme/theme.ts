// WithNav theme families (docs/design/README.md, "Design tokens — themes"). The assistant
// defaults to Moss Light for a calmer, personal feel; every family and dark mode work.

export type Family = "moss" | "tide" | "ayu" | "nord";
export type Mode = "light" | "dark";

type Tokens = Record<"bg" | "pn" | "sf" | "bd" | "tx" | "mu" | "ac" | "at" | "acfg" | "gr" | "rd" | "bl" | "pu" | "or", string>;

export const FAMILIES: Record<Family, { label: string; light: Tokens; dark: Tokens }> = {
  moss: {
    label: "Moss",
    light: { bg: "#f7f5ee", pn: "#efede3", sf: "#fdfcf7", bd: "#d7d5c7", tx: "#293027", mu: "#5f665a", ac: "#429c5a", at: "#197037", acfg: "#141d16", gr: "#577600", rd: "#c13c3b", bl: "#136b94", pu: "#784d96", or: "#ae6700" },
    dark: { bg: "#0b100c", pn: "#101511", sf: "#161d17", bd: "#262e27", tx: "#e6e1cf", mu: "#909487", ac: "#75d78d", at: "#75d78d", acfg: "#0b100c", gr: "#c8df58", rd: "#ea6a64", bl: "#6eb9dc", pu: "#be99da", or: "#ebb25f" },
  },
  tide: {
    label: "Tide",
    light: { bg: "#f2f8f8", pn: "#e9f2f3", sf: "#fbfefe", bd: "#cddbdc", tx: "#1f3137", mu: "#53676c", ac: "#1d9999", at: "#00696f", acfg: "#081e24", gr: "#2e7c35", rd: "#c53443", bl: "#0f68a2", pu: "#6f4fa1", or: "#c1552c" },
    dark: { bg: "#061115", pn: "#0a171b", sf: "#101e23", bd: "#213135", tx: "#d5e1e1", mu: "#87999e", ac: "#5ecbcb", at: "#5ecbcb", acfg: "#061115", gr: "#81d584", rd: "#ee6570", bl: "#6cb2ec", pu: "#b59be6", or: "#f69370" },
  },
  ayu: {
    label: "Ayu",
    light: { bg: "#fcfcfc", pn: "#f3f4f5", sf: "#ffffff", bd: "#dfe2e6", tx: "#4a5058", mu: "#6e7781", ac: "#ffaa33", at: "#a35f00", acfg: "#1f2328", gr: "#5c8a00", rd: "#d94f4f", bl: "#1a7bbf", pu: "#8052b8", or: "#c25d00" },
    dark: { bg: "#0b0e14", pn: "#0f131a", sf: "#151a23", bd: "#232a36", tx: "#bfbdb6", mu: "#7b8494", ac: "#e6b450", at: "#e6b450", acfg: "#0b0e14", gr: "#aad94c", rd: "#f07178", bl: "#59c2ff", pu: "#d2a6ff", or: "#ff8f40" },
  },
  nord: {
    label: "Nord",
    light: { bg: "#eceff4", pn: "#e5e9f0", sf: "#ffffff", bd: "#d0d7e3", tx: "#2e3440", mu: "#586174", ac: "#5e81ac", at: "#3f6591", acfg: "#eceff4", gr: "#4f7a3c", rd: "#b0424d", bl: "#3f6591", pu: "#7d5a78", or: "#a85a3f" },
    dark: { bg: "#2e3440", pn: "#292e39", sf: "#3b4252", bd: "#434c5e", tx: "#d8dee9", mu: "#8f9bb3", ac: "#88c0d0", at: "#88c0d0", acfg: "#2e3440", gr: "#a3be8c", rd: "#bf616a", bl: "#81a1c1", pu: "#b48ead", or: "#d08770" },
  },
};

// Persona marks reuse the WithNav crew colours: Coordinator nav, Budget lux, Ops vig, Shopper car.
const CREW: Record<Mode, Record<"nav" | "lux" | "vig" | "car", string>> = {
  dark: { nav: "#5ecaed", lux: "#f8ca65", vig: "#72d8b3", car: "#dca3e5" },
  light: { nav: "#036b9a", lux: "#8f5d04", vig: "#107460", car: "#85468f" },
};

export interface ThemeChoice {
  family: Family;
  /** `null` follows the operating system. */
  mode: Mode | null;
}

export function resolveMode(choice: ThemeChoice): Mode {
  if (choice.mode) return choice.mode;
  return typeof window !== "undefined" && window.matchMedia?.("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

export function themeVars(family: Family, mode: Mode): Record<string, string> {
  const tok = FAMILIES[family][mode];
  const crew = CREW[mode];
  const vars: Record<string, string> = {};
  for (const [k, v] of Object.entries(tok)) vars[`--${k}`] = v;
  for (const [k, v] of Object.entries(crew)) vars[`--${k}`] = v;
  vars["--la"] = crew.nav;
  vars["--tint"] = `color-mix(in srgb, ${tok.ac} 15%, transparent)`;
  vars["--shadow-s"] = mode === "dark" ? "rgba(0,0,0,.25)" : "rgba(40,45,35,.05)";
  vars["--shadow"] = mode === "dark" ? "rgba(0,0,0,.4)" : "rgba(40,45,35,.12)";
  return vars;
}

/** Sets the tokens on :root and makes `theme-color` follow the app theme, not only the OS. */
export function applyTheme(family: Family, mode: Mode) {
  const root = document.documentElement;
  for (const [k, v] of Object.entries(themeVars(family, mode))) root.style.setProperty(k, v);
  root.classList.toggle("dark", mode === "dark");
  root.style.colorScheme = mode;
  const header = FAMILIES[family][mode].pn;
  const metas = document.querySelectorAll<HTMLMetaElement>('meta[name="theme-color"]');
  metas.forEach((m) => {
    m.removeAttribute("media");
    m.content = header;
  });
}

const KEY = "assistant.theme";

export function loadTheme(): ThemeChoice {
  try {
    const raw = localStorage.getItem(KEY);
    if (raw) {
      const v = JSON.parse(raw) as Partial<ThemeChoice>;
      if (v.family && v.family in FAMILIES) return { family: v.family, mode: v.mode === "light" || v.mode === "dark" ? v.mode : null };
    }
  } catch {
    /* storage unavailable: defaults */
  }
  return { family: "moss", mode: "light" };
}

export function saveTheme(choice: ThemeChoice) {
  try {
    localStorage.setItem(KEY, JSON.stringify(choice));
  } catch {
    /* storage unavailable */
  }
}
