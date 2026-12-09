# PROTOTYPE — WithNav Assistant

This throwaway prototype reads one Thunderbird folder on demand and proposes workflows from French requests. It binds to `127.0.0.1` without authentication: do not expose the port. State is kept across restarts in a private SQLite file (see [Saved state](#saved-state)). Notifications and tasks are simulated; nothing is sent, paid, filed, or written back to mail. The workflow JSON is not the production format.

## Set up Thunderbird

1. Open Thunderbird, configure the mailbox and leave it running. Install the Thunderbird MCP extension if needed: in Thunderbird, Tools → Add-ons → Install from File, select `~/.local/share/thunderbird-mcp/dist/thunderbird-mcp.xpi`, then restart Thunderbird. In its Options allow access to the selected account and the `listAccounts`, `listFolders`, `searchMessages`, and `getMessage` tools. Provider consent and extension permissions remain yours to manage.
2. Create a private JSON file outside this repository, e.g. `~/.config/withnav-assistant/poc-mail.json`, containing the exact Thunderbird account ID and inbox folder URI:

   ```json
   {
     "account_id": "ACCOUNT_ID",
     "folder_path": "FOLDER_URI",
     "mcp": { "command": ["node", "/home/pixma/.local/share/thunderbird-mcp/mcp-bridge.cjs"] }
   }
   ```

   The harness starts the installed Node bridge over stdio. The bridge discovers Thunderbird's session connection file and token, normally `/tmp/thunderbird-mcp/connection.json`; do not copy its token into the config. Thunderbird's extension listens on a loopback port in 8765–8774. Account IDs and folder URIs can be obtained via the existing assistant's [Thunderbird capability probe](../assistant/README.md#thunderbird-capability-probe); its output contains private identifiers and its search can access message headers.

## Launch

From the repository root, with the existing server stopped by its operator:

```bash
ASSISTANT_POC_MAIL_CONFIG="$HOME/.config/withnav-assistant/poc-mail.json" \
ASSISTANT_POC_MODEL_URL='http://YOUR-OMNIROUTE/v1/chat/completions' \
ASSISTANT_POC_API_KEY='YOUR-API-KEY' \
ASSISTANT_POC_MODEL='YOUR-LOCAL-MODEL' \
cargo run -p assistant-poc
```

Open <http://127.0.0.1:8790/>. `ASSISTANT_POC_PORT` changes the port. The model URL is the complete OpenAI-compatible chat-completions endpoint. Each manual mail read sends the sender, subject, date and body to that model; choose and trust the configured endpoint. The exact messages sent are shown per mail. No background polling occurs.

## Try it

1. Ask in French for an invoice workflow that creates a task; inspect and approve it.
2. Ask for a receipt workflow that completes a task; inspect and approve it.
3. Select a period (default seven days) and limit (default and maximum 30).
4. Click **Lire mes mails** and inspect the classifications and model input.
5. See simulated tasks in Open and Done; a matching receipt can close an open task.

A follow-up chat message refines the pending proposal; approval always activates only the exact validated proposal. Each mail generates a `mail` event with sender, subject, date, the first 2,000 body characters and nullable extracted fields. Invoice and receipt events remain available separately; no other event kinds are accepted. After approval, **Rejouer sur les mails déjà lus** applies that workflow to the saved mail list without reading Thunderbird or invoking the model again. A workflow processes each mail at most once per approval; approving a replacement permits a new replay. A receipt is matched by vendor (case-insensitive, trimmed) and amount and passed to the approved receipt workflow with the matching task ID. The workflow controls the actual simulated action. No workflow is active initially.

## Saved state

The server saves its state to `~/.local/share/withnav-assistant-poc/state.sqlite3`, or to the path in `ASSISTANT_POC_STATE_DB`, after every change, and reloads it at start. The file is created `0600` in a `0700` directory, and an existing file is narrowed to `0600`. It holds:

- approved workflows, with the revision that keeps replay from acting twice, and the latest approval, which replay applies;
- the mails already read: sender, subject, date, the first 2,000 body characters (the `mail` event that replay sends needs them), the model's classification or error;
- the simulated tasks and notifications, the last trace, and which mail each approved workflow already processed.

The full mail body and the exact model input are not saved: after a restart each mail shows that the model input was not kept. A pending proposal is not saved; ask again after a restart. Stored workflows and classifications are validated again at start, and the server refuses to start if the file cannot be opened or holds invalid data. If a save fails, the request returns an error and the change is undone in memory as well.

To wipe everything the prototype remembers, stop the server and delete the file and its directory:

```bash
rm -r ~/.local/share/withnav-assistant-poc
```

## Limits and checks

- This is a best-effort recent-date snapshot, not a lossless arrival cursor. Old-dated mail, concurrent mailbox changes and messages outside the selected page can be missed. Thunderbird may refresh an IMAP folder internally while searching, even though this prototype calls only the four read tools and refuses all other tool names.
- Mail bodies larger than 256 KiB or withheld as encrypted fail the read; attachments are not saved or analysed. Text extraction can differ from the original HTML. Model classifications can be wrong; missing amount or vendor cannot create or match a task. Matching does not distinguish equal amounts in different currencies or multiple identical invoices.
- Processed mail identities are saved, so a restart does not repeat an action already taken. The same receipt can be matched only to an open task already present when processed.
- Model failures and invalid structured outputs appear per mail. No real model or real mail is needed for `python3 crates/assistant-poc/tests/smoke.py` and the scripted mail smoke test after building `assistant-poc`.
