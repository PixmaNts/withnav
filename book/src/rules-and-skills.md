# Rules and skills

## Rules

WithNav reads instruction files when a session starts or is resumed and sends them to the model. An
edit takes effect at the next session or resume. Later text is
closer to your work and wins. The order is:

1. Your global file: `~/.agents/AGENTS.md`, or `~/.claude/CLAUDE.md` if the first is missing.
2. The optional global supplement `~/.agents/rules.md`.
3. For each directory from the repository root down to the workspace: `AGENTS.md`, or `CLAUDE.md`
   if there is no `AGENTS.md`, then the optional `rules.md`.

The repository root is the nearest parent folder with a `.git` directory or file. Without git, it
is the workspace itself, so nothing above it is read. Each file is read once. A file over 16 KiB, or
what goes past 64 KiB in all, is cut with a visible marker.

## Skills

A skill is a folder with a `SKILL.md` file. WithNav finds skills when a session starts, lists them
to the model and adds the `skill` tool to load one by id. In the chat, `/skills` lets you pick a
skill to load for your next message.

The file starts with a YAML header. `name` and `description` are required. With
`disable-model-invocation: true`, the skill is not listed to the model. Other keys are ignored.

It looks in these places, nearest first:

1. For each directory from the workspace up to the repository root: `.agents/skills`,
   `.claude/skills`, `.opencode/skills`, and `.skills` (where `.skills/<name>/SKILL.md` holds
   the skills directly).
2. Any relative paths listed under `skills.paths` in your settings (`config.json`), resolved
   against the project repository root and refused if they escape the worktree.
3. Your `~/.agents/skills`, then `~/.claude/skills`.
4. Any absolute paths listed under `skills.paths` in your settings.

If two skills share an id, the nearer project scope wins. At the same distance, `.agents` beats `.claude`,
which beats `.opencode`, which beats `.skills`, which beats configured relative paths in the order they
are listed. All project skills beat user skills. For user skills, your own `~/.agents` beats `~/.claude`,
followed by configured absolute paths in the order they are listed. If two skills of equal rank
have the same id, neither is offered.

A skill loads only once you have validated its current content; a skill that changes asks again.
Its scripts are ordinary commands: they go through your [permission rules](permissions.md) like any
other call. See [Validated skills and flows](permissions.md#validated-skills-and-flows).
