// Stored images of a conversation: thumbnails, the full-size view and their object URLs. The bytes
// come from the loader the nearest ImageProvider is given, else from the page's SessionClient
// (nav's attachment route; the session panel's full-size view sits outside the conversation's
// provider); without either an image stays a placeholder.

import { createContext, useContext, useEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import type { ImageRef } from "../api/types";
import { SessionClientContext } from "../session/client";

export interface ShownImage {
  sessionId: string;
  image: ImageRef;
}

/** An attachment's bytes. */
export type LoadAttachment = (sessionId: string, attachmentId: string) => Promise<Blob>;

interface Scope {
  /** The session whose attachment route serves the images below. */
  sessionId: string | null;
  open: (shown: ShownImage) => void;
  load: LoadAttachment | null;
}

const ImageScope = createContext<Scope>({ sessionId: null, open: () => {}, load: null });

export function ImageProvider({ sessionId, open, load, children }: { sessionId: string | null; open?: (shown: ShownImage) => void; load?: LoadAttachment; children: ReactNode }) {
  const parent = useContext(ImageScope);
  return <ImageScope.Provider value={{ sessionId, open: open ?? parent.open, load: load ?? parent.load }}>{children}</ImageScope.Provider>;
}

// Object URLs of fetched attachments, counted by the components that show them. Past MAX_URLS,
// the oldest URLs nobody shows are released, so a long browsing session does not keep every
// picture in memory while a picture still on screen is never revoked under it.
const MAX_URLS = 128;

interface Entry {
  loading: Promise<string>;
  users: number;
}

const urls = new Map<string, Entry>();

function evictUnused() {
  for (const [key, entry] of urls) {
    if (urls.size <= MAX_URLS) return;
    if (entry.users > 0) continue;
    urls.delete(key);
    void entry.loading.then((u) => URL.revokeObjectURL(u), () => {});
  }
}

/** Takes a use of the URL of an attachment; `release` gives it back. */
export function acquireAttachmentUrl(sessionId: string, attachmentId: string, load: LoadAttachment): { loading: Promise<string>; release: () => void } {
  const key = `${sessionId}/${attachmentId}`;
  let entry = urls.get(key);
  if (!entry) {
    const loading = load(sessionId, attachmentId).then((bytes) => URL.createObjectURL(bytes));
    const created: Entry = { loading, users: 0 };
    loading.catch(() => {
      if (urls.get(key) === created) urls.delete(key);
    });
    urls.set(key, created);
    entry = created;
  }
  const held = entry;
  held.users += 1;
  evictUnused();
  let released = false;
  return {
    loading: held.loading,
    release: () => {
      if (released) return;
      released = true;
      held.users -= 1;
      evictUnused();
    },
  };
}

function useAttachmentUrl(sessionId: string | null, attachmentId: string): string | null | "error" {
  const scoped = useContext(ImageScope).load;
  const client = useContext(SessionClientContext);
  const load = scoped ?? client?.attachment ?? null;
  const key = sessionId && load ? `${sessionId}/${attachmentId}` : null;
  const [shown, setShown] = useState<{ key: string; url: string | "error" } | null>(null);
  useEffect(() => {
    if (!sessionId || !key || !load) return;
    let live = true;
    const { loading, release } = acquireAttachmentUrl(sessionId, attachmentId, load);
    loading.then(
      (url) => live && setShown({ key, url }),
      () => live && setShown({ key, url: "error" }),
    );
    return () => {
      live = false;
      release();
    };
  }, [sessionId, attachmentId, key, load]);
  return shown && shown.key === key ? shown.url : null;
}

export function imageLabel(image: ImageRef): string {
  const size = image.size ? ` · ${humanSize(image.size)}` : "";
  const sides = image.width && image.height ? ` · ${image.width}×${image.height}` : "";
  return `${image.name || "image"}${sides}${size}`;
}

export function humanSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MiB`;
}

/** Thumbnails of stored images; a click opens one large in the session panel. */
export function Thumbnails({ images }: { images: ImageRef[] }) {
  const scope = useContext(ImageScope);
  if (!images.length) return null;
  return (
    <div className="thumbs">
      {images.map((image, i) => (
        <Thumbnail key={`${image.attachment_id}:${i}`} image={image} scope={scope} />
      ))}
    </div>
  );
}

/** How far outside the visible part of the conversation a thumbnail starts loading. */
export const THUMB_MARGIN = "400px";

/**
 * Turns true once the element comes within THUMB_MARGIN of the visible part of the conversation,
 * and stays true. A long transcript would otherwise fetch every attachment it ever showed as soon
 * as it opens. The observer watches the conversation's scroll box: a viewport-rooted one would
 * ignore the margin inside it. Without IntersectionObserver, the element counts as near at once.
 */
function useNearView(ref: RefObject<HTMLElement | null>): boolean {
  const [near, setNear] = useState(() => typeof IntersectionObserver === "undefined");
  useEffect(() => {
    const el = ref.current;
    if (near || !el) return;
    const root = el.closest(".transcript, .subview");
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          observer.disconnect();
          setNear(true);
        }
      },
      { root, rootMargin: THUMB_MARGIN },
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, [ref, near]);
  return near;
}

function Thumbnail({ image, scope }: { image: ImageRef; scope: Scope }) {
  const ref = useRef<HTMLButtonElement>(null);
  const near = useNearView(ref);
  const url = useAttachmentUrl(near ? scope.sessionId : null, image.attachment_id);
  const label = imageLabel(image);
  return (
    <button
      ref={ref}
      type="button"
      className="thumb"
      title={`${label}: open in the panel`}
      disabled={!scope.sessionId}
      onClick={() => scope.sessionId && scope.open({ sessionId: scope.sessionId, image })}
    >
      {url && url !== "error" ? <img src={url} alt={label} /> : <span className="thumb-missing">{url === "error" ? "unavailable" : "…"}</span>}
    </button>
  );
}

/** One image at full size, for the session panel. */
export function ImageView({ shown }: { shown: ShownImage | null }) {
  const url = useAttachmentUrl(shown?.sessionId ?? null, shown?.image.attachment_id ?? "");
  if (!shown) return <div className="panel-empty">Click an image in the conversation to see it here.</div>;
  const label = imageLabel(shown.image);
  return (
    <>
      <div className="label">IMAGE · {label}</div>
      {url === "error" ? (
        <div className="panel-empty">This image is no longer available from the server.</div>
      ) : url ? (
        <a className="image-view" href={url} target="_blank" rel="noreferrer" title="Open in a new tab">
          <img src={url} alt={label} />
        </a>
      ) : null}
    </>
  );
}
