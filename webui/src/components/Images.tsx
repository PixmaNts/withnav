// nav web's images: the shared scope (`ImageScope.tsx`) reading nav's attachment route.

import type { ReactNode } from "react";
import { api } from "../api/client";
import { acquireAttachmentUrl as acquire, ImageProvider as Scope, type ShownImage } from "./ImageScope";

export { humanSize, imageLabel, ImageView, THUMB_MARGIN, Thumbnails, type LoadAttachment, type ShownImage } from "./ImageScope";

const load = (sessionId: string, attachmentId: string) => api.attachment(sessionId, attachmentId);

export function ImageProvider({ sessionId, open, children }: { sessionId: string | null; open?: (shown: ShownImage) => void; children: ReactNode }) {
  return <Scope sessionId={sessionId} open={open} load={load}>{children}</Scope>;
}

/** Takes a use of the URL of an attachment of nav's; `release` gives it back. */
export const acquireAttachmentUrl = (sessionId: string, attachmentId: string) => acquire(sessionId, attachmentId, load);
