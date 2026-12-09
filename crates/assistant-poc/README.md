# PROTOTYPE — WithNav Assistant

This throwaway prototype proposes workflows from French requests. It binds only to loopback, has no authentication and must not be exposed beyond your machine. All state is in memory and disappears on restart. Its workflow JSON is not the production format; notifications and tasks are simulated, with no real delivery, filing or payment.

Run from the repository root:

```bash
ASSISTANT_POC_MODEL_URL='https://your-provider.example/v1/chat/completions' \
ASSISTANT_POC_API_KEY='your-api-key' \
ASSISTANT_POC_MODEL='your-model' \
cargo run -p assistant-poc
```

Open <http://127.0.0.1:8790/>. Set `ASSISTANT_POC_PORT` to change the port. The URL is the full OpenAI-compatible chat-completions endpoint, not just its base URL. The key is read only from the environment. Choose a trusted provider: the request and any validation errors are sent to it. With any model variable absent or empty, the server still starts, but cannot generate proposals.

Describe a workflow in French, inspect the explanation, trigger, each condition, action, arguments and JSON, then approve or refuse. Nothing is active initially. Approval activates the exact validated server-side proposal, replacing an active workflow with the same event kind; refusal discards only the pending proposal. A new request replaces the pending proposal, not active workflows. One correction attempt is made when validation fails; remaining errors are displayed and cannot be approved. Requests are independent: the displayed conversation is not sent as history to the model.

Try an approved workflow using the invoice or receipt preset, or enter a custom event kind and JSON payload. Each action has its own condition. N0 expressions in arguments use `{"n0":"fields.amount"}`; other JSON values are literals. The trace shows conditions, evaluated arguments, fake outputs and errors. The bundled JSON examples in `workflows/` illustrate the format but are not active on startup.

For a local, credential-free check, build the binary and run `python3 crates/assistant-poc/tests/smoke.py`. It starts a scripted model and the prototype on temporary loopback ports. It exercises correction, approval, event execution, invalid and valid refusals, and startup without model configuration.
