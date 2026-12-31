{{#include ../../vscode-withnav/README.md}}

## Known limits

These are known and accepted for now.

| What you see | Why, and what to do |
| --- | --- |
| After an update that keeps the version number, such as a package built from a branch, the panel stays off and a warning names the running server. | Two builds of one version have no order, so neither replaces the other. Reload the window, **then** run the `nav serve stop` command the warning gives, and reload again. Stopped before the first reload, the old extension starts the server again at once. |
| Right after an update, a warning says the previous server is working or waits for an authorisation, and the panel stays off. | The new panel does not talk to that server. Answer what waits before you update. Otherwise answer it with `nav web` from the previous `nav` (the previous extension's `bin/nav`, while it is still on disk), then reload the window. `serve stop --force`, which the warning offers, gives the request up: its call does not run. |
| A subagent opened while it works shows only the text written since you opened it. | The text of an answer is not stored while it streams. All of it is there once the answer is finished. |
| A secret revoked from the key button still reads « saved » on the card that took it. | The card keeps what it last did. The list behind the key button says what is still there. |
| A long command of a subagent is cut in its middle on the card once you have answered it. | The card reads the whole command from the subagent only while it waits. The subagent's transcript has it. |
| At 290 pixels wide with `withnav.chat.fontSize` at 18 or 22, the composer's buttons take three or four rows. | The text size scales the whole panel, and two rows no longer hold the buttons. A wider panel gives them room. |
| Three error notifications appear if `nav serve` is killed. | They come from the editor's language client while the extension starts the server again. The panel takes its conversations up again by itself. |
