# The metacognition gets read-only tools under a small budget

A metacognition that cannot look beyond the edited file can only comment on local syntax, but one
that chains tool calls stops being fast. It receives pre-built context (repository map, symbol
outline, shared context) plus read-only tools (read, grep, symbol lookup) capped at about two calls
per remark. Only the cognition has the full toolset (ADR 0001).

Note, 2026-12-22: only part of this was built. The read-only tools are `read` and `grep`
(`src/navigator/metacognition/tools.rs`). The repository map, the symbol outline and the symbol
lookup do not exist. The context built in advance is the diff, the text around the change, the
diagnostics and the intent. The budget is counted in rounds of tool calls: one for an ordinary remark,
three when the Captain asked for help, within 60 seconds for the whole remark.

Naming status: the human role is now called the Captain and the product WithNav;
see [ADR 0014](0014-rebrand-withnav.md). Original decision wording is retained.
