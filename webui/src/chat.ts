// The chat of a WithNav conversation, for any product that shows one: nav web, and the
// assistant's Conversation tab, which builds this module into its own single-file page. It reaches
// no credential: every request goes through the SessionClient the product provides. `chat.test.ts`
// keeps it that way.

export { HttpError, permissionAnswerError } from "./api/errors";
export { keys } from "./api/keys";
export type { CommandOutcome, ContentBlock, ContextSnapshot, Envelope, ModelEntry, SessionListEntry, SessionSummary, SkillsBody } from "./api/types";
export { CommandPalette, type PaletteCommand, type PalettePage } from "./components/CommandPalette";
export { Composer, EMPTY_DRAFT, MAX_IMAGE_BYTES, type ComposerCapabilities, type ComposerDraft, type ComposerDrafts, type ComposerHandle } from "./components/Composer";
export { ConfirmDialog } from "./components/ConfirmDialog";
export { ImageProvider, ImageView, type ShownImage } from "./components/ImageScope";
export { Markdown } from "./components/Markdown";
export { ModelPicker } from "./components/ModelPicker";
export { PermissionFocusContext, PermissionHoldContext } from "./components/PermissionCard";
export { SessionRows } from "./components/SessionRows";
export { EmptySession, Transcript } from "./components/Transcript";
export { sessionTitle, type ClientCommand } from "./lib/compose";
export { useSessionsQuery, useSkillsQuery, useSummaryQuery } from "./session/chatQueries";
export { SessionClientContext, useSessionClient, type CreateRequest, type PermissionBinding, type PermissionDecision, type SessionClient } from "./session/client";
export { emptyView, reduce, waitingSecret, type AskAnswer, type SessionView } from "./session/reducer";
export { ChatLabelsContext, NAV_LABELS, NAV_WORDS, type AttachmentLabels, type ChatLabels, type ChatWords } from "./session/labels";
export { isRasterImage } from "./session/uploads";
export { useSessionChat, type Draft, type SessionChat, type Selection } from "./session/useSessionChat";
