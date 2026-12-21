// WithNav mock data. Values follow docs/design (README, SETTINGS, INSTINCTFLOW, MEMORY .md) and the webui source.

export type Crew = "captain" | "nav" | "vigie" | "lux" | "mousse" | "cartographe" | "sondeur" | "build" | "plan" | "metacognition"
export const CREW: Record<Crew, { name: string; color: string; role: string }> = {
  captain: { name: "Captain", color: "var(--color-foreground)", role: "you" },
  nav: { name: "Nav", color: "var(--nav)", role: "the agent you talk to" },
  build: { name: "build", color: "var(--color-primary)", role: "all tools; edits ask" },
  plan: { name: "plan", color: "var(--wn-bl)", role: "read-only; writes the intent record" },
  vigie: { name: "Vigie", color: "var(--vig)", role: "The Lookout · read-only scouting" },
  lux: { name: "Lux", color: "var(--lux)", role: "The Expert Advisor · reviews" },
  mousse: { name: "Mousse", color: "var(--mou)", role: "The Lightweight Deckhand · local edits" },
  cartographe: { name: "Cartographe", color: "var(--car)", role: "The Cartographer · maps modules" },
  sondeur: { name: "Sondeur", color: "var(--son)", role: "The Deep Diver · root causes" },
  metacognition: { name: "Metacognition", color: "var(--wn-pu)", role: "reviews and remarks" },
}

export type Session = { id: string; title: string; meta: string; agent: "build" | "plan"; state: "streaming" | "idle" | "done" | "waiting"; waiting?: string; subs?: { name: Crew; state: "running" | "idle" | "done" }[]; muted?: boolean }
export type Workspace = { id: string; name: string; path: string; branch: string; dirty?: number; mode?: "yolo" | "bypass"; sessions: Session[] }
export const WORKSPACES: Workspace[] = [
  { id: "ra", name: "rust-agent", path: "~/dev/rust-agent", branch: "develop", dirty: 3, sessions: [
    { id: "refactor-parser", title: "refactor-parser", meta: "Today · 14 msgs · drift 0.86", agent: "build", state: "waiting", waiting: "rm -rf ~/.cache/omniroute/models && cargo clean", subs: [{ name: "vigie", state: "running" }, { name: "lux", state: "idle" }] },
    { id: "fix-ci-clippy", title: "fix-ci-clippy", meta: "Today · 6 msgs", agent: "plan", state: "idle", subs: [{ name: "lux", state: "done" }] },
    { id: "sse-reconnect", title: "sse-reconnect", meta: "Yesterday · 22 msgs", agent: "build", state: "done" },
    { id: "docs-plugin-api", title: "docs-plugin-api", meta: "Mon · 9 msgs", agent: "build", state: "done" },
  ] },
  { id: "om", name: "omniroute", path: "~/dev/omniroute", branch: "main", sessions: [
    { id: "combo-routing", title: "combo-routing", meta: "Today · 31 msgs", agent: "build", state: "waiting", waiting: "gh pr comment 412 --body-file review.md", subs: [{ name: "vigie", state: "done" }] },
    { id: "rate-limit-backoff", title: "rate-limit-backoff", meta: "Tue · 8 msgs", agent: "build", state: "done" },
  ] },
  { id: "df", name: "dotfiles", path: "~/dotfiles", branch: "main", mode: "bypass", sessions: [{ id: "nvim-lsp-setup", title: "nvim-lsp-setup", meta: "Sep 24 · 5 msgs", agent: "build", state: "done", muted: true }] },
]

export type Model = { gw: string; pv: string; id: string; ctx: string; caps: string; vars: string[]; api: "chat" | "systemone" | "fim" }
export const MODELS: Model[] = [
  { gw: "omniroute", pv: "cc", id: "claude-opus-5-5", ctx: "200k", caps: "tools · parallel", vars: ["high", "low"], api: "chat" },
  { gw: "omniroute", pv: "zai", id: "glm-5.3", ctx: "200k", caps: "tools · parallel", vars: ["high", "low"], api: "chat" },
  { gw: "omniroute", pv: "openai", id: "gpt-6-luna", ctx: "400k", caps: "tools · parallel", vars: ["low", "medium", "high"], api: "chat" },
  { gw: "omniroute", pv: "openai", id: "gpt-6-astra", ctx: "400k", caps: "tools · parallel", vars: ["medium", "high", "xhigh"], api: "chat" },
  { gw: "omniroute", pv: "opencode-go", id: "deepseek-v4-flash", ctx: "128k", caps: "tools · parallel", vars: ["low", "high"], api: "chat" },
  { gw: "omniroute", pv: "combo", id: "deepseek-v4-flash", ctx: "128k", caps: "tools", vars: ["low", "high"], api: "chat" },
  { gw: "omniroute", pv: "example", id: "decision-model", ctx: "64k", caps: "typed answers", vars: [], api: "systemone" },
  { gw: "inception", pv: "", id: "mercury-edit-2", ctx: "128k", caps: "fim · 512 out", vars: [], api: "fim" },
]
export const modelName = (m: Model) => `${m.gw}/${m.pv ? m.pv + "/" : ""}${m.id}`

export type Agent = { name: Crew; mode: "primary" | "subagent" | "all"; model: string; variant: string; file: string }
export const AGENTS: Agent[] = [
  { name: "build", mode: "primary", model: "omniroute/cc/claude-opus-5-5", variant: "high", file: "built in" },
  { name: "plan", mode: "primary", model: "omniroute/zai/glm-5.3", variant: "high", file: "built in" },
  { name: "vigie", mode: "subagent", model: "omniroute/openai/gpt-6-luna", variant: "medium", file: ".withnav/agents/vigie.md" },
  { name: "lux", mode: "subagent", model: "omniroute/openai/gpt-6-astra", variant: "high", file: ".withnav/agents/lux.md" },
  { name: "mousse", mode: "subagent", model: "omniroute/opencode-go/deepseek-v4-flash", variant: "low", file: ".withnav/agents/mousse.md" },
  { name: "cartographe", mode: "subagent", model: "omniroute/openai/gpt-6-luna", variant: "medium", file: "~/.config/withnav/agents/cartographe.md" },
  { name: "sondeur", mode: "all", model: "omniroute/cc/claude-opus-5-5", variant: "high", file: "~/.config/withnav/agents/sondeur.md" },
]
export const LAYERS = [
  { id: "reflex", name: "Reflex", api: "fim", model: "inception/mercury-edit-2", note: "Ghost text. Runs when an IDE is attached (VS Code connected).", status: "180 ms" },
  { id: "instinct", name: "Instinct", api: "systemone", model: "omniroute/example/decision-model", note: "Typed decisions. Fixed 2 s deadline. Runs InstinctFlow, permission review, the pipeline.", status: "typed Q&A" },
  { id: "metacognition", name: "Metacognition", api: "chat", model: "omniroute/combo/deepseek-v4-flash", variant: "low", note: "Reviews and remarks. Also reviews risky calls in parallel with you.", status: "remarks" },
  { id: "cognition", name: "Cognition", api: "chat", model: "default agent: build", note: "One model per agent. Several agents and subagents at once.", status: "busy" },
] as const

/* ---------- memory ---------- */
export type Authority = "captain said" | "captain accepted" | "observed" | "assumed"
export type Kind = "decision" | "convention" | "preference" | "environment" | "pitfall"
export type Scope = "global" | "group" | "project" | "session"
export type MemVersion = { v: number; change: "created" | "updated" | "invalidated" | "restored" | "rescoped"; by: string; when: string; session: string; reason: string; text: string }
export type MemItem = {
  id: string; title: string; kind: Kind; scope: Scope; scopeName?: string; authority: Authority; status: "active" | "proposed" | "superseded" | "invalidated" | "expired"
  decision: string; why?: string; quote: string; quoteSession: string; horizon: "task" | "feature" | "project"; pinned?: boolean; seen: number; when: string; session: string
  versions: MemVersion[]; relations?: { kind: "supersedes" | "superseded by" | "conflicts with"; id: string }[]; seenBy?: { session: string; turn: string; why: string }[]; expires?: string
}
export const MEMORY: MemItem[] = [
  { id: "mem_01JD7K2", title: "Inspect OmniRoute and agent configs over Tailscale only", kind: "environment", scope: "global", authority: "captain said", status: "active", decision: "Reach the OmniRoute host and agent configs through Tailscale, never the public address.", why: "The public port is closed on purpose.", quote: "go through tailscale, the public port is closed and stays closed", quoteSession: "combo-routing", horizon: "project", pinned: true, seen: 9, when: "Nov 12", session: "combo-routing",
    versions: [{ v: 1, change: "created", by: "Captain (/remember)", when: "Nov 12, 10:04", session: "combo-routing", reason: "—", text: "Inspect OmniRoute and agent configs over Tailscale only" }],
    seenBy: [{ session: "combo-routing", turn: "turn 31", why: "pinned" }, { session: "refactor-parser", turn: "turn 4", why: "match: omniroute" }] },
  { id: "mem_01JD7M9", title: "Kyber projects use conventional commits with a scope", kind: "convention", scope: "group", scopeName: "kyber", authority: "captain said", status: "active", decision: "Commit messages follow `type(scope): subject`.", quote: "conventional commits, always with a scope, for everything kyber", quoteSession: "kyber-auth", horizon: "project", seen: 14, when: "Oct 30", session: "kyber-auth",
    versions: [{ v: 1, change: "created", by: "Captain (/remember)", when: "Oct 30, 16:20", session: "kyber-auth", reason: "—", text: "Kyber projects use conventional commits with a scope" }] },
  { id: "mem_01JDA3Q", title: "Permission `requested` is judged against the conversation, not the command", kind: "decision", scope: "project", scopeName: "WithNav", authority: "captain accepted", status: "active", decision: "Whether the Captain asked for a call is judged from the conversation, with no fixed threshold on the command text.", why: "A fixed 0.8 threshold asked about harmless commands and missed requested deletions.", quote: "yes, judge it on what I asked, not on how the command looks", quoteSession: "permission-review", horizon: "feature", seen: 6, when: "Nov 28", session: "permission-review",
    versions: [
      { v: 2, change: "updated", by: "proposed by Nav, accepted by the Captain", when: "Nov 28, 11:42", session: "permission-review", reason: "The threshold asked about harmless commands.", text: "Permission `requested` is judged against the conversation, not the command" },
      { v: 1, change: "created", by: "Captain", when: "Nov 3, 09:15", session: "instinct-perms", reason: "—", text: "Permission `requested` uses a fixed threshold 0.8" },
    ], relations: [{ kind: "supersedes", id: "mem_01JC1P0" }], seenBy: [{ session: "refactor-parser", turn: "turn 12", why: "scope: project WithNav" }] },
  { id: "mem_01JC1P0", title: "Permission `requested` uses a fixed threshold 0.8", kind: "decision", scope: "project", scopeName: "WithNav", authority: "captain said", status: "superseded", decision: "Ask when the request probability is under 0.8.", quote: "use 0.8 for now", quoteSession: "instinct-perms", horizon: "feature", seen: 3, when: "Nov 3", session: "instinct-perms",
    versions: [{ v: 1, change: "created", by: "Captain", when: "Nov 3, 09:15", session: "instinct-perms", reason: "—", text: "Permission `requested` uses a fixed threshold 0.8" }], relations: [{ kind: "superseded by", id: "mem_01JDA3Q" }] },
  { id: "mem_01JD9B1", title: "Passive goal notes stay off until the shadow results show they are useful", kind: "decision", scope: "project", scopeName: "WithNav", authority: "captain said", status: "active", decision: "Goal notes are only injected when a check is contradicted; passive notes stay off.", why: "Shadow mode first, then decide.", quote: "keep passive notes off until we see the shadow numbers", quoteSession: "goal-watch", horizon: "feature", seen: 4, when: "Nov 21", session: "goal-watch",
    versions: [{ v: 1, change: "created", by: "Captain (/remember)", when: "Nov 21, 18:02", session: "goal-watch", reason: "—", text: "Passive goal notes stay off until the shadow results show they are useful" }] },
  { id: "mem_01JDB7T", title: "Prefers tmux sessions per role for long work", kind: "preference", scope: "global", authority: "captain said", status: "active", decision: "Long-running work goes in a tmux session named after its role.", quote: "one tmux session per role, please", quoteSession: "sse-reconnect", horizon: "project", seen: 7, when: "Nov 19", session: "sse-reconnect",
    versions: [{ v: 1, change: "created", by: "Captain", when: "Nov 19, 21:40", session: "sse-reconnect", reason: "—", text: "Prefers tmux sessions per role for long work" }] },
  { id: "mem_01JDC2F", title: "`cargo test` needs `--features test-support`", kind: "pitfall", scope: "project", scopeName: "WithNav", authority: "observed", status: "active", decision: "Run tests with `cargo test --features test-support`; without it 41 tests are skipped silently.", quote: "error[E0433]: failed to resolve: use of undeclared crate `test_support`", quoteSession: "fix-ci-clippy", horizon: "project", seen: 11, when: "Today", session: "fix-ci-clippy",
    versions: [{ v: 1, change: "created", by: "observed by Nav", when: "Today, 09:12", session: "fix-ci-clippy", reason: "Same failure in 3 sessions.", text: "`cargo test` needs `--features test-support`" }] },
  { id: "mem_01JDC5H", title: "Public API of `Config::load` stays unchanged", kind: "decision", scope: "session", scopeName: "refactor-parser", authority: "captain said", status: "active", decision: "`Config::load(p)` keeps its signature during the parser swap.", quote: "Keep Config::load(p) as it is.", quoteSession: "refactor-parser", horizon: "task", seen: 1, when: "Today", session: "refactor-parser",
    versions: [{ v: 1, change: "created", by: "Captain (/remember)", when: "Today, 14:01", session: "refactor-parser", reason: "—", text: "Public API of `Config::load` stays unchanged" }] },
  { id: "mem_01JDC8A", title: "Snapshots use insta with redacted timestamps", kind: "convention", scope: "project", scopeName: "WithNav", authority: "captain accepted", status: "active", decision: "Snapshot tests use insta; timestamps are redacted.", quote: "ok", quoteSession: "sse-reconnect", horizon: "project", seen: 5, when: "Nov 18", session: "sse-reconnect",
    versions: [{ v: 1, change: "created", by: "proposed by Nav, accepted by the Captain", when: "Nov 18, 15:22", session: "sse-reconnect", reason: "—", text: "Snapshots use insta with redacted timestamps" }] },
  { id: "mem_01JDD0K", title: "The Captain works mostly in the evening", kind: "preference", scope: "global", authority: "assumed", status: "active", decision: "Long jobs can be scheduled for the evening.", quote: "(no direct quote: inferred from session times)", quoteSession: "—", horizon: "project", seen: 0, when: "Nov 25", session: "—",
    versions: [{ v: 1, change: "created", by: "assumed by Nav", when: "Nov 25", session: "—", reason: "Session times", text: "The Captain works mostly in the evening" }] },
  { id: "mem_01JDD3W", title: "Infra hosts are reached by Tailscale name, not IP", kind: "environment", scope: "group", scopeName: "infra", authority: "captain said", status: "active", decision: "Use `nas`, `omni` and `ci` MagicDNS names.", quote: "use the tailscale names, IPs move", quoteSession: "nas-backup", horizon: "project", seen: 8, when: "Oct 14", session: "nas-backup",
    versions: [{ v: 1, change: "created", by: "Captain", when: "Oct 14, 20:11", session: "nas-backup", reason: "—", text: "Infra hosts are reached by Tailscale name, not IP" }] },
  { id: "mem_01JDD9Z", title: "Run clippy with `-D warnings` before every push", kind: "convention", scope: "project", scopeName: "WithNav", authority: "captain said", status: "invalidated", decision: "—", quote: "clippy -D warnings before push", quoteSession: "fix-ci-clippy", horizon: "project", seen: 12, when: "Nov 2", session: "fix-ci-clippy",
    versions: [{ v: 2, change: "invalidated", by: "Captain", when: "Nov 26, 10:00", session: "fix-ci-clippy", reason: "CI runs it now.", text: "Run clippy with `-D warnings` before every push" }, { v: 1, change: "created", by: "Captain", when: "Nov 2", session: "fix-ci-clippy", reason: "—", text: "Run clippy with `-D warnings` before every push" }] },
]
export const MEM_NEEDS = [
  { id: "n1", kind: "Proposed · group scope", title: "Kyber services log in JSON with a `trace_id`", scope: "group kyber", quote: "all kyber services log json, with the trace id", session: "kyber-auth", expires: "expires in 9 days" },
  { id: "n2", kind: "Would supersede", title: "Snapshots use insta with redacted timestamps and sorted maps", scope: "project WithNav", quote: "and sort the maps too, the diffs are noisy", session: "sse-reconnect", expires: "expires in 3 days", against: "Snapshots use insta with redacted timestamps" },
  { id: "n3", kind: "Confirm the wording", title: "Mousse handles edits under 40 lines", scope: "project WithNav", quote: "ok", session: "refactor-parser", expires: "expires in 6 days" },
]

/* ---------- projects ---------- */
export const GROUPS = [
  { id: "kyber", name: "kyber", members: 3, items: 2 }, { id: "infra", name: "infra", members: 2, items: 1 }, { id: "perso", name: "perso", members: 2, items: 0 }, { id: "none", name: "No group", members: 1, items: 0 },
]
export const PROJECTS = [
  { id: "withnav", name: "WithNav", repo: "~/dev/rust-agent", remote: "github.com/PixmaNts/withnav", groups: ["perso"], worktrees: [{ path: "~/dev/rust-agent", branch: "develop" }, { path: "~/dev/Navai-worktrees/assistant", branch: "feat/assistant" }, { path: "~/dev/Navai-worktrees/v0.9.0", branch: "release/v0.9.0" }],
    sessions: [{ title: "refactor-parser", agent: "build", status: "waiting for you", when: "2 min" }, { title: "fix-ci-clippy", agent: "plan", status: "idle", when: "1 h" }, { title: "sse-reconnect", agent: "build", status: "done", when: "yesterday" }],
    history: ["Nov 4 · added to perso by the Captain", "Oct 2 · created from session sse-reconnect"] },
  { id: "omniroute", name: "omniroute", repo: "~/dev/omniroute", remote: "github.com/PixmaNts/omniroute", groups: ["infra"], worktrees: [{ path: "~/dev/omniroute", branch: "main" }], sessions: [{ title: "combo-routing", agent: "build", status: "waiting for you", when: "5 min" }], history: ["Oct 14 · added to infra"] },
  { id: "kyber-auth", name: "kyber-auth", repo: "~/work/kyber/auth", remote: "git.kyber.example/auth", groups: ["kyber"], worktrees: [{ path: "~/work/kyber/auth", branch: "main" }], sessions: [{ title: "kyber-auth", agent: "build", status: "done", when: "Oct 30" }], history: [] },
]

/* ---------- pipeline ---------- */
export const PIPE = {
  edit: {
    events: ["save", "idle", "diagnostic"], filters: [["min_changed_lines", "3"], ["cooldown", "45 s"]], prompt: "prompts/state.md",
    questions: [["worth_attention", "score", "Does this change deserve the Captain's attention now?", ""], ["route", "choice", "Which layer should look at it: metacognition or none?", ""], ["drift", "score", "How far is the code from the intent record?", "needs has_intent"], ["contradicts_conversation", "yes-probability", "Does the code contradict what was just agreed?", "needs has_conversation"]],
    branches: [["drift > 0.80", "only if has_intent", 0.8, "wake Nav"], ["contradicts_conversation > 0.80", "only if has_conversation", 0.8, "wake Nav"], ["worth_attention > 0.85 && route == metacognition", "", 0.85, "remark"], ["else", "", 0, "silent"]],
  },
  conv: {
    events: ["conversation"], filters: [["min_changed_lines", "n/a (no file change)"], ["cooldown", "30 s"]], prompt: "prompts/conversation_state.md",
    questions: [["code_contradicts_conversation", "yes-probability", "Does the code already contradict what the Captain and Nav just agreed?", "needs has_conversation"]],
    branches: [["code_contradicts_conversation > 0.80", "only if has_conversation", 0.8, "remark"], ["else", "", 0, "silent"]],
  },
} as const
export const REPLAY = [
  ["14:02", "save", "config.rs", "worth 0.93 · route meta", "remark", "remark", "useful"],
  ["14:06", "idle", "incr.rs", "worth 0.78 · route meta", "remark", "silent", "noise"],
  ["14:11", "diagnostic", "mod.rs", "worth 0.74 · route meta", "remark", "silent", "noise"],
  ["14:32", "save", "config.rs", "drift 0.86 · has_intent", "wake", "wake", "useful"],
  ["14:40", "conversation", "", "contradicts 0.83", "remark", "remark", "useful"],
] as const

export const WORST: [string, string][] = [
  ["refactor-parser", "refactor-the-toml-parser-into-an-incremental-streaming-one-without-breaking-config-load"],
  ["~/dev/rust-agent", "~/dev/clients/kyber-industries/monorepo/services/rust-agent-orchestrator"],
  ["src/parser/incr.rs", "crates/withnav-core/src/configuration/parsing/incremental/streaming_tokenizer.rs"],
  ["Inspect OmniRoute and agent configs over Tailscale only", "Inspect OmniRoute, the agent configs and every gateway catalogue over Tailscale only, never over the public address, including from CI"],
  ["claude-opus-5-5", "claude-opus-5-5-20261115-extended-context-preview"],
  ["combo-routing", "combo-routing-with-weighted-fallback-and-per-provider-rate-limit-budgets"],
]
