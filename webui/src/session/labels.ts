// The words a chat uses for its agent, its review and its conversations. nav web keeps its own
// (NAV_LABELS, the default); another product provides its words through ChatLabelsContext.

import { createContext, useContext } from "react";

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
}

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
