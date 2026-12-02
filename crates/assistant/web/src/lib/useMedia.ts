import { useSyncExternalStore } from "react";

function media(query: string) {
  return {
    subscribe: (cb: () => void) => {
      const m = window.matchMedia(query);
      m.addEventListener("change", cb);
      return () => m.removeEventListener("change", cb);
    },
    get: () => window.matchMedia(query).matches,
  };
}

const phone = media("(max-width: 640px)");

/** Phone layout: the sidebar becomes a tab bar, buttons grow to 44px, detail opens as a sheet. */
export function useIsPhone(): boolean {
  return useSyncExternalStore(phone.subscribe, phone.get, () => false);
}
