# Issue tracker: GitHub issues, and local notes for drafts

Two places, two purposes:

| Place | What goes there |
| --- | --- |
| [GitHub issues](https://github.com/PixmaNts/withnav/issues) | What must be followed and published: a bug, a feature, work that stays open after the session. Public reports arrive here too. |
| `.scratch/` | Drafts: a spec being written, the tickets of a piece of work in progress, research notes. |

`.scratch/` is local to the maintainer's machine and ignored by git: nobody else sees it, and it can
disappear. So:

- **A decision never stays only in local notes.** It goes to an ADR in `docs/adr/`, or to the
  specification it changes (for the assistant, `docs/architecture/assistant-engine.md`).
- Work that must outlive the session becomes a GitHub issue.
- A tracked file never sends its reader to a file of `.scratch/`.

## Conventions of the local notes

- One feature per directory: `.scratch/<feature-slug>/`
- The spec is `.scratch/<feature-slug>/spec.md`
- Implementation issues are one file per ticket at `.scratch/<feature-slug>/issues/<NN>-<slug>.md`, numbered from `01`, never a single combined tickets file
- Triage state is recorded as a `Status:` line near the top of each issue file (see `triage-labels.md` for the role strings)
- Comments and conversation history append to the bottom of the file under a `## Comments` heading

## When a skill says "publish to the issue tracker"

Write a draft: a new file under `.scratch/<feature-slug>/` (creating the directory if needed). When it
must be followed or published, open a GitHub issue. Publishing is public: ask the maintainer first
unless he asked for it.

## When a skill says "fetch the relevant ticket"

A path is a local note: read that file. A number alone is a GitHub issue: `gh issue view <number>`.

## Wayfinding operations

Used by `/wayfinder`. The **map** is a file with one **child** file per ticket.

- **Map**: `.scratch/<effort>/map.md` (the Notes / Decisions-so-far / Fog body).
- **Child ticket**: `.scratch/<effort>/issues/NN-<slug>.md`, numbered from `01`, with the question in the body. A `Type:` line records the ticket type (`research`/`prototype`/`grilling`/`task`); a `Status:` line records `claimed`/`resolved`.
- **Blocking**: a `Blocked by: NN, NN` line near the top. A ticket is unblocked when every file it lists is `resolved`.
- **Frontier**: scan `.scratch/<effort>/issues/` for files that are open, unblocked, and unclaimed; first by number wins.
- **Claim**: set `Status: claimed` and save before any work.
- **Resolve**: append the answer under an `## Answer` heading, set `Status: resolved`, then append a context pointer (gist + link) to the map's Decisions-so-far in `map.md`.
