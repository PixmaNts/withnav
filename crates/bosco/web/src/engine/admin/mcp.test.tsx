// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { McpScreen } from "./mcp"
import { disconnected } from "../api"

const http = {
  id: "remote", type: "http", enabled: true, origin: "https://one.test", command: null,
  headers: { Authorization: "Bearer {secret:jeton}", "X-Team": null }, env: {}, startup_timeout_ms: null, call_timeout_ms: 5000,
}
const local = {
  id: "local", type: "stdio", enabled: false, origin: null, command: ["/bin/echo", "with spaces", "$LITERAL"],
  headers: {}, env: { TOKEN: "{env:TOKEN}", MODE: "{env:MODE}" }, startup_timeout_ms: null, call_timeout_ms: null,
}
/** A listed server as the page sends it back whole. */
const whole = ({ id: _id, origin: _origin, ...declaration }: typeof http | typeof local) => declaration
const listing = (servers: object[] = [http, local], revision = "first") => ({ revision, applies: "next_message", servers })
const reply = (value: object, status = 200) => new Response(JSON.stringify(value), { status, headers: { "content-type": status < 400 ? "application/json" : "application/problem+json" } })
/** A refusal exactly as the service writes it: an RFC 9457 problem whose `errors` hold the reason or the users. */
const refusal = (status: number, code: string, ...errors: { code: string; message: string }[]) =>
  reply({ status, title: "Refused", code, errors: errors.map((entry) => ({ path: "", ...entry })) }, status)

const signedOut = vi.fn(), notify = vi.fn(), goSecrets = vi.fn()
disconnected.subscribe(signedOut)
/** Serves `answers` in order and opens the screen; `sent(n)` is the n-th request after the first read. */
async function open(...answers: Response[]) {
  const fetch = vi.fn()
  for (const answer of answers) fetch.mockResolvedValueOnce(answer)
  vi.stubGlobal("fetch", fetch)
  render(<McpScreen notify={notify} goSecrets={goSecrets} />)
  await waitFor(() => expect(screen.queryByRole("status")).toBeNull())
  const sent = (at: number) => ({ url: fetch.mock.calls[at][0], method: fetch.mock.calls[at][1].method, body: JSON.parse(fetch.mock.calls[at][1].body) })
  return { fetch, sent }
}
const click = (name: string | RegExp) => fireEvent.click(screen.getByRole("button", { name }))
const type = (label: string | RegExp, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } })
const dialog = async (name: string | RegExp) => within(await screen.findByRole("alertdialog", { name }))
const alertText = async () => (await screen.findByRole("alert")).textContent

beforeEach(() => vi.clearAllMocks())
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("the list", () => {
  it("shows the empty state and when a change applies", async () => {
    await open(reply(listing([])))
    expect(screen.getByText("Aucun serveur MCP déclaré")).toBeTruthy()
    expect(screen.getByText(/Une modification s’applique dès le prochain message/)).toBeTruthy()
  })

  it("shows each server: its origin or its exact command, its names, whether it is enabled", async () => {
    await open(reply(listing()))
    const [first, second] = within(screen.getByRole("list", { name: "Serveurs déclarés" })).getAllByRole("listitem")
    expect(first.textContent).toContain("HTTP : https://one.test")
    expect(first.textContent).toContain("En-têtes définis : Authorization, X-Team")
    expect(second.textContent).toContain('["/bin/echo","with spaces","$LITERAL"]')
    expect(second.textContent).toContain("Variables définies : TOKEN, MODE")
    expect((screen.getByRole("switch", { name: "Activer remote" }) as HTMLInputElement).checked).toBe(true)
    expect((screen.getByRole("switch", { name: "Activer local" }) as HTMLInputElement).checked).toBe(false)
  })

  it("writes out the characters of a command that would not show", async () => {
    await open(reply(listing([{ ...local, command: ["/bin/echo", "a\u202eb"] }])))
    expect(screen.getByRole("listitem").textContent).toContain('["/bin/echo","a\\u202eb"]')
  })

  it.each([
    ["an invisible combining character", "a\u034fb", "a\\u034fb"],
    ["a variation selector", "a\ufe0fb", "a\\ufe0fb"],
    ["a Hangul filler", "a\u3164b", "a\\u3164b"],
    ["a no-break space", "a\u00a0b", "a\\u00a0b"],
    ["a Cyrillic look-alike", "p\u0430ypal", "p\\u0430ypal"],
    ["a mark apart from its letter", "e\u0301", "e\\u0301"],
    ["a character outside the basic plane", "\u{1d41a}", "\\ud835\\udc1a"],
    ["a delete character", "a\u007fb", "a\\u007fb"],
    ["French text as it is", "été Œuvre ça ~", "été Œuvre ça ~"],
  ])("writes %s visibly in the program, the arguments and the variable names", async (_, raw, shown) => {
    await open(reply(listing([{ ...local, command: [`/bin/${raw}`, raw], env: { [raw]: "{env:X}" } }])), refusal(409, "mcp_confirm_command"))
    const argv = `["/bin/${shown}","${shown}"]`
    expect(screen.getByRole("listitem").textContent).toContain(argv)
    expect(screen.getByRole("listitem").textContent).toContain(`Variables définies : ${shown}`)
    fireEvent.click(screen.getByRole("switch", { name: "Activer local" }))
    const asked = await dialog("Autoriser cette commande ?")
    expect(asked.getByText((text) => text === argv)).toBeTruthy()
    expect(asked.getByText((text) => text === `Variables transmises : ${shown}.`)).toBeTruthy()
    fireEvent.click(asked.getByRole("button", { name: "Annuler" }))
  })

  it("marks the server whose reference cannot be resolved, by name, and lets it be disabled and removed", async () => {
    const stuck = { ...http, unresolved: { code: "secret_missing", secret: "jeton" } }
    const { sent } = await open(reply(listing([stuck, local])), reply(listing([{ ...stuck, enabled: false }, local], "second")))
    const [first, second] = screen.getAllByRole("listitem")
    expect(first.textContent).toContain("Le secret « jeton » n’est pas enregistré.")
    expect(first.textContent).toContain("Les personas ne pourront pas démarrer, même si ce serveur est désactivé")
    expect(second.textContent).not.toContain("démarrer, même")
    click("Ouvrir les secrets")
    expect(goSecrets).toHaveBeenCalledOnce()
    expect((screen.getByRole("button", { name: "Supprimer remote" }) as HTMLButtonElement).disabled).toBe(false)
    fireEvent.click(screen.getByRole("switch", { name: "Activer remote" }))
    await waitFor(() => expect(notify).toHaveBeenCalledWith({ tone: "warn", text: "Enregistré, mais une référence de secret reste à corriger." }))
    expect(sent(1).body).toEqual({ revision: "first", server: { ...whole(http), enabled: false } })
  })

  it.each([
    ["secret_unreadable", "Le coffre des secrets ne peut pas être lu."],
    ["secret_invalid", "Un secret enregistré contient des caractères refusés à cet endroit."],
  ])("says why a reference is unresolved (%s)", async (code, text) => {
    await open(reply(listing([{ ...http, unresolved: { code, secret: null } }])))
    expect(screen.getByRole("listitem").textContent).toContain(text)
  })

  it.each([
    ["not_json", "Le fichier n’est pas un objet JSON valide."],
    ["literal_value", "Chaque valeur est une référence"],
    ["mcp_unreadable", "Il n’a pas pu être lu."],
  ])("asks to repair a file the service refuses (%s) and offers no edit", async (code, text) => {
    await open(refusal(409, "mcp_unreadable", { code, message: "raw english reason" }))
    const shown = await alertText()
    expect(shown).toContain("Le fichier persona-mcp.json ne peut pas être utilisé ; il n’a pas été modifié.")
    expect(shown).toContain(text)
    expect(shown).not.toContain("raw english")
    expect(screen.queryByRole("button", { name: /Ajouter/ })).toBeNull()
  })

  it("leads to the Secrets screen when a named secret is missing", async () => {
    await open(refusal(409, "mcp_unreadable", { code: "secret_missing", message: "x" }))
    expect(await alertText()).toContain("n’est pas enregistré")
    click("Ouvrir les secrets")
    expect(goSecrets).toHaveBeenCalledOnce()
  })

  it("hands an ended session back", async () => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(refusal(401, "unauthenticated")))
    render(<McpScreen notify={notify} goSecrets={goSecrets} />)
    await waitFor(() => expect(signedOut).toHaveBeenCalledOnce())
  })
})

it("reads a server's references again once the owner corrected the secret", async () => {
  await open(reply(listing([{ ...http, unresolved: { code: "secret_missing", secret: "jeton" } }])), reply(listing([http])))
  click("Vérifier à nouveau")
  await waitFor(() => expect(screen.getByRole("listitem").textContent).not.toContain("démarrer, même"))
})

describe("an HTTP server", () => {
  it("is added with its headers and timeouts, then the owner is told when it applies", async () => {
    const { sent } = await open(reply(listing([])), reply(listing([http], "second"), 201))
    click("Ajouter un serveur HTTP")
    type("Identifiant", "remote")
    type("Adresse", "https://one.test/mcp?k=v")
    type("En-têtes", "Authorization=Bearer {secret:jeton}\n\nX-Pair={env:A=B}")
    type("Délai d’appel (ms)", "5000")
    click("Enregistrer")
    expect(await screen.findByText("HTTP : https://one.test")).toBeTruthy()
    expect(sent(1)).toEqual({ url: "/api/v1/admin/mcp", method: "POST", body: { revision: "first", id: "remote", server: {
      type: "http", enabled: true, url: "https://one.test/mcp?k=v", command: null, env: {}, startup_timeout_ms: null, call_timeout_ms: 5000,
      headers: { Authorization: "Bearer {secret:jeton}", "X-Pair": "{env:A=B}" },
    } } })
    expect(notify).toHaveBeenCalledWith({ tone: "ok", text: "Enregistré. Les conversations ont ce changement dès leur prochain message." })
    expect(screen.queryByRole("form")).toBeNull()
  })

  it("is sent back whole: a removed line goes, a value it was not shown and the address stay", async () => {
    const { sent } = await open(reply(listing()), reply(listing([{ ...http, headers: { "X-Team": null } }], "second")))
    click("Modifier remote")
    expect(screen.getByText(/Seul le début de l’adresse enregistrée est affiché : https:\/\/one\.test\. Laissez ce champ vide pour la conserver entière/)).toBeTruthy()
    expect((screen.getByLabelText("Adresse") as HTMLInputElement).value).toBe("")
    expect((screen.getByLabelText("En-têtes") as HTMLTextAreaElement).value).toBe("Authorization=Bearer {secret:jeton}\nX-Team=")
    expect(screen.getByText(/Une valeur vide est écrite à la main dans le fichier/)).toBeTruthy()
    type("En-têtes", "X-Team=")
    click("Enregistrer")
    expect(await screen.findByText("En-têtes définis : X-Team")).toBeTruthy()
    expect(sent(1)).toEqual({ url: "/api/v1/admin/mcp/remote", method: "PUT", body: { revision: "first", server: { ...whole(http), headers: { "X-Team": null } } } })
  })

  it("goes back to the default timeout when its field is emptied", async () => {
    const { sent, fetch } = await open(reply(listing()), reply(listing()))
    click("Modifier remote")
    type("Délai d’appel (ms)", "")
    click("Enregistrer")
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(2))
    expect(sent(1).body.server).toEqual({ ...whole(http), call_timeout_ms: null })
  })

  it("asks before its headers go to another address", async () => {
    const { sent, fetch } = await open(reply(listing()), refusal(409, "mcp_origin_changed"), reply(listing([], "second")))
    click("Modifier remote")
    type("Adresse", "https://two.test/mcp")
    click("Enregistrer")
    const asked = await dialog("Envoyer les en-têtes à la nouvelle adresse ?")
    expect(asked.getByText(/seront envoyés à https:\/\/two\.test\/mcp au lieu de https:\/\/one\.test\./)).toBeTruthy()
    expect(sent(1).body.confirm_origin).toBeUndefined()
    fireEvent.click(asked.getByRole("button", { name: "Envoyer à la nouvelle adresse" }))
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(3))
    expect(sent(2).body).toEqual({ revision: "first", server: { ...whole(http), url: "https://two.test/mcp" }, confirm_origin: true })
  })
})

describe("a program", () => {
  it("is added only once its exact command is confirmed", async () => {
    const { sent, fetch } = await open(reply(listing([])), refusal(409, "mcp_confirm_command"), reply(listing([local], "second"), 201))
    click("Ajouter une commande locale")
    type("Identifiant", "local")
    type("Programme (chemin absolu)", "/bin/echo")
    type("Arguments (un par ligne)", "with spaces\n$LITERAL")
    type("Variables", "TOKEN={env:TOKEN}")
    click("Enregistrer")
    const asked = await dialog("Autoriser cette commande ?")
    expect(asked.getByText('["/bin/echo","with spaces","$LITERAL"]')).toBeTruthy()
    expect(asked.getByText("Variables transmises : TOKEN.")).toBeTruthy()
    expect(asked.getByText(/s’exécute sur la machine qui héberge Bosco, avec ses droits/)).toBeTruthy()
    const first = sent(1).body
    expect(first).toEqual({ revision: "first", id: "local", server: {
      type: "stdio", enabled: true, command: ["/bin/echo", "with spaces", "$LITERAL"], env: { TOKEN: "{env:TOKEN}" }, headers: {},
      startup_timeout_ms: null, call_timeout_ms: null,
    } })
    // What was sent is what is confirmed: the fields cannot move under the question.
    expect(screen.getByLabelText("Identifiant").closest("fieldset")!.disabled).toBe(true)
    fireEvent.click(asked.getByRole("button", { name: "Autoriser la commande" }))
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(3))
    expect(sent(2).body).toEqual({ ...first, confirm_command: true })
  })

  it("warns beside the arguments that they are stored and shown in clear", async () => {
    await open(reply(listing([])))
    click("Ajouter une commande locale")
    const field = screen.getByLabelText("Arguments (un par ligne)")
    expect(document.getElementById(field.getAttribute("aria-describedby")!)!.textContent).toBe("Les arguments sont enregistrés et affichés en clair : n’y mettez pas de mot de passe. Passez un secret par une variable.")
  })

  it("keeps a variable named like a built-in property of the page", async () => {
    const { sent, fetch } = await open(reply(listing([local])), reply(listing([local], "second")))
    click("Modifier local")
    type("Variables", "__proto__={env:X}\nconstructor={env:Y}")
    click("Enregistrer")
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(2))
    expect(Object.entries(sent(1).body.server.env)).toEqual([["__proto__", "{env:X}"], ["constructor", "{env:Y}"]])
  })

  it("shows the variables an edit leaves it with, and keeps a command that was not edited", async () => {
    // One argument holding a line break: the text field alone would read it back as two.
    const odd = { ...local, command: ["/bin/echo", "one\ntwo"] }
    const { sent } = await open(reply(listing([odd])), refusal(409, "mcp_confirm_command"))
    click("Modifier local")
    type("Variables", "MODE={env:MODE}\nLEVEL={env:X}")
    click("Enregistrer")
    const asked = await dialog("Autoriser cette commande ?")
    expect(asked.getByText('["/bin/echo","one\\ntwo"]')).toBeTruthy()
    expect(asked.getByText("Variables transmises : MODE, LEVEL.")).toBeTruthy()
    expect(sent(1).body.server).toEqual({ ...whole(odd), env: { MODE: "{env:MODE}", LEVEL: "{env:X}" } })
  })

  it("is enabled only once its command is confirmed, and stays off when the owner gives up", async () => {
    const { sent, fetch } = await open(reply(listing()), refusal(409, "mcp_confirm_command"))
    fireEvent.click(screen.getByRole("switch", { name: "Activer local" }))
    const asked = await dialog("Autoriser cette commande ?")
    expect(asked.getByText('["/bin/echo","with spaces","$LITERAL"]')).toBeTruthy()
    expect(sent(1)).toEqual({ url: "/api/v1/admin/mcp/local", method: "PUT", body: { revision: "first", server: { ...whole(local), enabled: true } } })
    fireEvent.click(asked.getByRole("button", { name: "Annuler" }))
    expect(screen.queryByRole("alertdialog")).toBeNull()
    expect((screen.getByRole("switch", { name: "Activer local" }) as HTMLInputElement).checked).toBe(false)
    expect(fetch).toHaveBeenCalledTimes(2)
  })
})

describe("withdrawing a server", () => {
  const inUse = () => refusal(409, "mcp_in_use", { code: "persona", message: "budget" }, { code: "persona", message: "shopper" }, { code: "workflow", message: "recherche" })

  it("asks before removing it, then names who uses it", async () => {
    const { sent, fetch } = await open(reply(listing()), inUse(), reply(listing([local], "second")))
    click("Supprimer remote")
    const first = await dialog("Supprimer remote ?")
    expect(fetch).toHaveBeenCalledTimes(1)
    fireEvent.click(first.getByRole("button", { name: "Supprimer" }))
    const second = await dialog("Ce serveur est utilisé")
    expect(second.getByText("Personas : budget, shopper.")).toBeTruthy()
    expect(second.getByText("Workflows : recherche.")).toBeTruthy()
    expect(sent(1)).toEqual({ url: "/api/v1/admin/mcp/remote", method: "DELETE", body: { revision: "first" } })
    fireEvent.click(second.getByRole("button", { name: "Confirmer quand même" }))
    await waitFor(() => expect(screen.queryByRole("button", { name: "Modifier remote" })).toBeNull())
    expect(sent(2).body).toEqual({ revision: "first", confirm_in_use: true })
  })

  it("names who uses it before disabling it", async () => {
    const { sent, fetch } = await open(reply(listing()), inUse(), reply(listing()))
    fireEvent.click(screen.getByRole("switch", { name: "Activer remote" }))
    const asked = await dialog("Ce serveur est utilisé")
    fireEvent.click(asked.getByRole("button", { name: "Confirmer quand même" }))
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(3))
    expect(sent(2)).toEqual({ url: "/api/v1/admin/mcp/remote", method: "PUT", body: { revision: "first", server: { ...whole(http), enabled: false }, confirm_in_use: true } })
  })
})

describe("an incomplete check of who uses a server", () => {
  it.each([
    [[], "Usage impossible à vérifier"],
    [[{ code: "persona", message: "budget" }], "Ce serveur est utilisé"],
  ])("is said, and still needs the confirmation (%#)", async (known, title) => {
    const { sent, fetch } = await open(reply(listing()), refusal(409, "mcp_in_use", ...known, { code: "incomplete", message: "x" }), reply(listing()))
    fireEvent.click(screen.getByRole("switch", { name: "Activer remote" }))
    const asked = await dialog(title)
    expect(asked.getByText("La vérification est incomplète : des définitions de personas sont illisibles. D’autres personas utilisent peut-être ce serveur.")).toBeTruthy()
    fireEvent.click(asked.getByRole("button", { name: "Confirmer quand même" }))
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(3))
    expect(sent(2).body.confirm_in_use).toBe(true)
  })
})

describe("a refusal", () => {
  it("names the server whose reference blocks the change of another", async () => {
    const other = reply({ code: "mcp_invalid", errors: [{ code: "secret_missing", path: "/remote", message: "x" }] }, 400)
    await open(reply(listing([http, { ...local, enabled: true }])), other)
    fireEvent.click(screen.getByRole("switch", { name: "Activer local" }))
    expect(await alertText()).toContain("Serveur concerné : remote.")
  })

  it.each([
    ["server_id", "L’identifiant contient 1 à 24 lettres minuscules"],
    ["url", "L’adresse commence par http:// ou https://"],
    ["command", "Le programme est indiqué par son chemin absolu"],
    ["literal_value", "n’y écrivez pas le secret lui-même"],
    ["reference", "Une référence est mal écrite"],
    ["value_form", "Une valeur est une seule référence, {env:NOM} ou {secret:nom}, éventuellement précédée de Bearer, Basic ou Token et d’une espace"],
    ["secret_missing", "Ajoutez-le dans Administration › Secrets"],
    ["secret_unreadable", "Le coffre des secrets ne peut pas être lu"],
    ["header_name", "Un nom d’en-tête est invalide ou réservé"],
    ["env_name", "Un nom de variable est invalide"],
    ["timeout", "Un délai est un nombre entier de millisecondes"],
    ["duplicate_name", "Un même nom est indiqué deux fois"],
    ["declaration", "La déclaration ne respecte pas le format attendu"],
  ])("says %s in French and keeps what was typed", async (code, text) => {
    await open(reply(listing()), refusal(400, "mcp_invalid", { code, message: "raw english reason" }))
    click("Modifier remote")
    type("En-têtes", "X-New={env:NEW}")
    click("Enregistrer")
    const shown = await alertText()
    expect(shown).toContain(text)
    expect(shown).toContain("Rien n’a été écrit.")
    expect(shown).not.toContain("raw english")
    expect((screen.getByLabelText("En-têtes") as HTMLTextAreaElement).value).toBe("X-New={env:NEW}")
  })

  it.each([
    [409, "mcp_exists", "Cet identifiant est déjà utilisé."],
    [409, "mcp_linked", "persona-mcp.json est un lien symbolique"],
    [400, "malformed", "La demande est trop longue ou mal formée."],
    [500, "internal", "Impossible d’enregistrer ce serveur MCP."],
  ])("explains %i %s", async (status, code, text) => {
    await open(reply(listing()), refusal(status, code))
    click("Modifier remote")
    click("Enregistrer")
    expect(await alertText()).toContain(text)
  })

  it("of a stale list offers to reload it, and closes the form opened on the old one", async () => {
    const { fetch } = await open(reply(listing()), refusal(409, "mcp_changed"), reply(listing([{ ...http, origin: "https://moved.test" }], "second")))
    click("Modifier remote")
    click("Enregistrer")
    expect(await alertText()).toContain("Les serveurs MCP ont changé depuis votre lecture. Rien n’a été écrit.")
    click("Recharger la liste")
    await screen.findByText("HTTP : https://moved.test")
    expect(screen.queryByRole("form")).toBeNull()
    expect(fetch).toHaveBeenCalledTimes(3)
  })

  it("of a badly typed line is shown before anything is sent", async () => {
    const { fetch } = await open(reply(listing()))
    click("Modifier remote")
    for (const [lines, text] of [["Authorization", "Saisissez un nom et une référence par ligne"], ["A={env:X}\nA={env:Y}", "Un même nom est indiqué deux fois"]]) {
      type("En-têtes", lines)
      click("Enregistrer")
      await waitFor(async () => expect(await alertText()).toContain(text))
    }
    expect(fetch).toHaveBeenCalledTimes(1)
  })

  it("that never arrived says the write may have succeeded", async () => {
    const { fetch } = await open(reply(listing()))
    fetch.mockRejectedValueOnce(new TypeError("network"))
    fireEvent.click(screen.getByRole("switch", { name: "Activer remote" }))
    expect(await alertText()).toContain("l’enregistrement a peut-être abouti")
  })
})

it("explains why the other servers wait while one is being edited", async () => {
  await open(reply(listing()))
  click("Modifier remote")
  expect((screen.getByRole("button", { name: "Modifier local" }) as HTMLButtonElement).disabled).toBe(true)
  expect(screen.getByText(/Enregistrez ou annulez la saisie en cours/)).toBeTruthy()
  click("Annuler la saisie")
  expect((screen.getByRole("button", { name: "Modifier local" }) as HTMLButtonElement).disabled).toBe(false)
})

describe("a token typed in the form", () => {
  it("is sent apart from the references, with the header it goes in", async () => {
    const { sent } = await open(reply(listing([])), reply(listing([http], "second"), 201))
    click("Ajouter un serveur HTTP")
    type("Identifiant", "remote")
    type("Adresse", "https://one.test/mcp")
    expect((screen.getByLabelText("Jeton (facultatif)") as HTMLInputElement).type).toBe("password")
    type("Jeton (facultatif)", "typed-token")
    click("Enregistrer")
    expect(await screen.findByText("HTTP : https://one.test")).toBeTruthy()
    expect(sent(1).body).toMatchObject({ revision: "first", id: "remote", server: { url: "https://one.test/mcp", headers: {} }, token: { header: "Authorization", value: "typed-token" } })
  })

  it("shows where it will really be sent", async () => {
    await open(reply(listing([])))
    click("Ajouter un serveur HTTP")
    type("Adresse", "https://c\u0430mofox.example/mcp")
    expect(screen.getByRole("form").textContent).toContain("Le jeton sera envoyé à https://xn--")
    expect(screen.getByText(/caractères non latins ou accentués/)).toBeTruthy()
  })
})
