// The words a chat uses for its agent, its review and its conversations. nav web keeps its own
// (NAV_LABELS, the default); another product provides its words through ChatLabelsContext.

import { createContext, useContext } from "react";
import { NAV_WORDS, type ChatWords } from "./words";

export { NAV_WORDS, type ChatWords };

/** The words around what a message carries besides text. */
export interface AttachmentLabels {
  attachImages: string;
  attachImagesHint: string;
  attachFiles: string;
  takePhoto: string;
  /** The list of what the message will carry. */
  pending: string;
  remove: (name: string) => string;
  imageTooLarge: (names: string) => string;
  fileTooLarge: (names: string) => string;
  emptyFile: (names: string) => string;
  notImage: (names: string) => string;
  tooMany: (max: number) => string;
  textOnly: string;
  notWithCommand: string;
  size: (bytes: number) => string;
  /** A thumbnail's button, from the image's name and size. */
  openImage: (label: string) => string;
  unavailable: string;
  fullSize: (label: string) => string;
  newTab: string;
  gone: string;
}

export interface ChatLabels {
  /** The empty composer's placeholder. */
  placeholder: string;
  /** Send's hint while a turn runs. */
  queued: string;
  /** A permission card while the automatic review runs. */
  reviewing: string;
  /** A card the automatic review allowed. */
  allowedByReview: string;
  /** What follows "Denied." on a card refused without a message. */
  deniedFollowUp: string;
  /** An answer refused because the review already started the call. */
  alreadyStarted: string;
  /** A conversation without a title yet. */
  untitled: string;
  /** The delete button of a conversation row, followed by its title. */
  deleteConversation: string;
  /** Absent: nav's words. */
  attachments?: AttachmentLabels;
  /** Every other word of the chat. Absent: nav's. */
  words?: ChatWords;
}

/** `10 B`, `1.2 KiB`, `3.4 MiB`. */
export function humanSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MiB`;
}

export const NAV_ATTACHMENTS: AttachmentLabels = {
  attachImages: "Attach images",
  attachImagesHint: "Attach images (or paste or drop them in the message)",
  attachFiles: "Attach files",
  takePhoto: "Take a photo",
  pending: "Images to send",
  remove: (name) => `Remove ${name}`,
  imageTooLarge: (names) => `${names}: larger than 3.75 MiB, not attached.`,
  fileTooLarge: (names) => `${names}: larger than 20 MB, not attached.`,
  emptyFile: (names) => `${names}: empty, not attached.`,
  notImage: (names) => `${names} is not an image: attach a PNG, JPEG, GIF, WebP or SVG file.`,
  tooMany: (max) => `A message carries at most ${max} images.`,
  textOnly: "This conversation takes text only: images are not sent.",
  notWithCommand: "Images go with a message, not with a command.",
  size: humanSize,
  openImage: (label) => `${label}: open in the panel`,
  unavailable: "unavailable",
  fullSize: (label) => `IMAGE · ${label}`,
  newTab: "Open in a new tab",
  gone: "This image is no longer available from the server.",
};

export const NAV_LABELS: ChatLabels = {
  placeholder: "What course would you like to set?  /skill  /command",
  queued: "Queued: Nav reads it when this turn ends",
  reviewing: "Metacognition is reviewing…",
  allowedByReview: "Allowed once by Metacognition.",
  deniedFollowUp: "Nav proposes an alternative.",
  alreadyStarted: "Already started by Metacognition — it ran once.",
  untitled: "Untitled session",
  deleteConversation: "Delete session",
};

export const ChatLabelsContext = createContext<ChatLabels>(NAV_LABELS);

export const useChatLabels = () => useContext(ChatLabelsContext);

export const useChatWords = () => useChatLabels().words ?? NAV_WORDS;

export const useAttachmentLabels = () => useChatLabels().attachments ?? NAV_ATTACHMENTS;
