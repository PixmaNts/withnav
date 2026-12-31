// nav web's stars, kept by the browser. Apart from `favorites.tsx`: the shared chat reads no storage.

import { useState, type ReactNode } from "react";
import { FavoritesContext, type FavoriteKind, type Favorites } from "./favorites";

const KEY = "withnav.favorites";

function stored(): Pick<Favorites, FavoriteKind> {
  try {
    const value = JSON.parse(localStorage.getItem(KEY) ?? "{}");
    const list = (names: unknown) => (Array.isArray(names) ? names.filter((n) => typeof n === "string") : []);
    return { models: list(value.models), agents: list(value.agents) };
  } catch {
    return { models: [], agents: [] };
  }
}

export function BrowserFavorites({ children }: { children: ReactNode }) {
  const [lists, setLists] = useState(stored);
  const toggle = (kind: FavoriteKind, name: string) => {
    const names = lists[kind];
    const next = { ...lists, [kind]: names.includes(name) ? names.filter((n) => n !== name) : [...names, name] };
    setLists(next);
    try { localStorage.setItem(KEY, JSON.stringify(next)); } catch { /* Blocked or full: kept for this page. */ }
  };
  return <FavoritesContext.Provider value={{ ...lists, toggle }}>{children}</FavoritesContext.Provider>;
}
