# PROTOTYPE — WithNav Assistant

Run with `cargo run -p assistant-poc`, then open `http://127.0.0.1:8787/` (or the configured port). The server binds only to loopback and has no authentication; do not expose it beyond your machine. Restarting wipes the in-memory state. This is a prototype, not a production workflow format. The bundled editable examples are `workflows/invoice.json` and `workflows/receipt.json`.

Set `ASSISTANT_POC_PORT=9000` before the command to use a different port.

Load the **invoice** preset and click **Run request**. It sends a fake notification to the owner and creates an in-memory task. Load the **receipt** preset and click **Run request**; it marks `task-1` done. All three tools are fake; nothing is sent externally or persisted.

`GET /api/state` returns `{workflows,outbox,tasks,trace}`. `POST /api/run` accepts `{"kind":"invoice","payload":{"amount":125,"vendor":"Acme"},"workflows":[...]}`; pass the current editable workflow array in `workflows`. The response is the full state. N0 expressions in arguments use an explicit object, for example `{"n0":"fields.amount + 10"}`. Other JSON values remain literal. Conditions are N0 expressions too. Trace entries include condition text/results, evaluated arguments, fake-tool outputs, errors, and a final state snapshot. Validation or N0 errors stop the remaining effects for that run.
