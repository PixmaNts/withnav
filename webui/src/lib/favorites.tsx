// The models and agents the Captain starred, listed first. Each product keeps them its own way:
// nav web in the browser, the VS Code panel in the editor. Without them (Bosco), no star.

import { createContext, useContext } from "react";

export type FavoriteKind = "models" | "agents";

export interface Favorites {
  models: readonly string[];
  agents: readonly string[];
  toggle: (kind: FavoriteKind, name: string) => void;
}

export const FavoritesContext = createContext<Favorites | null>(null);

/** The stars of one list; `null` where the product has none. */
export function useFavorites(kind: FavoriteKind) {
  const all = useContext(FavoritesContext);
  return all && { has: (name: string) => all[kind].includes(name), toggle: (name: string) => all.toggle(kind, name) };
}

/** The shortcut that stars the highlighted row; AltGr writes a letter. */
export const isStarShortcut = (e: React.KeyboardEvent) => e.ctrlKey && e.altKey && e.code === "KeyF" && !e.getModifierState("AltGraph");

export function Star({ on, toggle }: { on: boolean; toggle: () => void }) {
  return (
    <span className="star" aria-hidden title="Favorite (Ctrl+Alt+F)" onClick={(e) => { e.stopPropagation(); toggle(); }}>
      {on ? "★" : "☆"}
    </span>
  );
}
