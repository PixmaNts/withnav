// Motion exists only where state changes under the owner's eyes (ASSISTANT.md, Motion and
// feedback). Folds open in 260ms and close in 220ms on cubic-bezier(0.23,1,0.32,1); under
// prefers-reduced-motion only opacity remains. Switching datasets is chrome, never animated.

import { createContext, useContext, useEffect, useRef, useState } from "react";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";

export const EASE_OUT = [0.23, 1, 0.32, 1] as const;
export const FOLD_IN = { duration: 0.26, ease: EASE_OUT };
export const FOLD_OUT = { duration: 0.22, ease: EASE_OUT };

/** When true, nothing animates: set for a moment while the dev data switch swaps datasets. */
export const InstantContext = createContext(false);
export const useInstant = () => useContext(InstantContext);

/** Variants of a slot that opens from zero height and folds shut. */
export function useFoldMotion() {
  const reduced = useReducedMotion();
  const instant = useInstant();
  if (instant) return { initial: false as const, animate: { opacity: 1, height: "auto" }, exit: { opacity: 0, height: 0, transition: { duration: 0 } } };
  if (reduced)
    return {
      initial: { opacity: 0 },
      animate: { opacity: 1, transition: { duration: 0.15 } },
      exit: { opacity: 0, transition: { duration: 0.15 } },
    };
  return {
    initial: { opacity: 0, height: 0 },
    animate: { opacity: 1, height: "auto", transition: { height: FOLD_IN, opacity: { duration: 0.22 } } },
    exit: { opacity: 0, height: 0, transition: { height: FOLD_OUT, opacity: { duration: 0.16 } } },
  };
}

/**
 * Shows or hides its children with a fold. Spacing belongs to the element that leaves: put the
 * gap inside the fold (padding), never on the parent, so nothing stays behind when it shuts.
 */
export function Fold({ show, children, className }: { show: boolean; children: React.ReactNode; className?: string }) {
  const m = useFoldMotion();
  return (
    <AnimatePresence initial={false}>
      {show && (
        <motion.div key="fold" className={className} style={{ overflow: "hidden" }} {...m}>
          {children}
        </motion.div>
      )}
    </AnimatePresence>
  );
}

/**
 * Arrival tracking: every key present at the first render counts as already seen, so opening a
 * screen never animates; a key that shows up later is "new" for as long as its element lives.
 */
export function useArrivals(keys: string[] | undefined): (key: string) => boolean {
  const seen = useRef<Set<string> | null>(null);
  const fresh = useRef(new Set<string>());
  const instant = useInstant();
  if (keys) {
    if (!seen.current || instant) {
      seen.current = new Set(keys);
    } else {
      for (const k of keys) {
        if (!seen.current.has(k)) {
          seen.current.add(k);
          fresh.current.add(k);
        }
      }
    }
  }
  return (k) => fresh.current.has(k);
}

/**
 * Keeps a just-closed record on screen for `ms` so its acknowledgement shows where the owner
 * acted (or where the other surface's answer lands), then lets it fold away. Only records seen
 * open while mounted linger: revisiting a screen shows no stale acknowledgements.
 */
export function useLingering<T extends { id: string }>(list: T[] | undefined, isOpen: (x: T) => boolean, ms = 5000) {
  const wasOpen = useRef(new Set<string>());
  // Computed during render, not in an effect: the closing render must already keep the record,
  // or it would leave and come back.
  const since = useRef(new Map<string, number>());
  const [, expire] = useState(0);
  const instant = useInstant();

  if (list) {
    for (const x of list) {
      if (isOpen(x)) {
        wasOpen.current.add(x.id);
        since.current.delete(x.id); // reopened (Undo): no longer lingering
      } else if (wasOpen.current.has(x.id)) {
        wasOpen.current.delete(x.id);
        if (!instant) since.current.set(x.id, Date.now());
      }
    }
  }

  const pending = [...since.current.values()];
  useEffect(() => {
    if (!pending.length) return;
    const next = Math.min(...pending) + ms - Date.now();
    const t = setTimeout(() => {
      const now = Date.now();
      for (const [id, t0] of since.current) if (now - t0 >= ms - 20) since.current.delete(id);
      expire((n) => n + 1);
    }, Math.max(0, next));
    return () => clearTimeout(t);
  });

  return (id: string) => since.current.has(id);
}
