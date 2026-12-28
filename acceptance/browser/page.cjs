// Drives Bosco's page in a real Chromium. Reads one JSON argument, prints one JSON line per
// check (`{name, ok, detail}`), then `{done: true}`: a run cut off before that line is a failure.
const { writeFileSync } = require("node:fs")
const { chromium } = require("playwright-core")

const input = JSON.parse(process.argv[2])
const { browser: executablePath, scenario, link, url, shots } = input
const say = (line) => console.log(JSON.stringify(line))
const check = (name, ok, detail = "") => say({ name, ok: Boolean(ok), detail })

const SCREENS = [
  ["aujourdhui", "Aujourd’hui"],
  ["taches", "Travail"],
  ["workflows", "Workflows"],
  ["conversation", "Conversation"],
  ["personas", "Personas"],
  ["administration", "Administration"],
]
const WIDTHS = [360, 1280]

/** Everything the page complains about: uncaught errors, and what the browser logs as an error. */
function listen(page) {
  const errors = []
  page.on("pageerror", (error) => errors.push(`uncaught: ${error.message}`))
  page.on("console", (message) => {
    if (message.type() === "error") errors.push(`console: ${message.text()} ${message.location().url}`)
  })
  return errors
}

/** What sticks out to the right: the page itself, and the column that scrolls inside it. */
const overflow = (page) => page.evaluate(() => {
  const wide = []
  for (const element of [document.documentElement, document.querySelector("main")]) {
    if (element && element.scrollWidth > element.clientWidth + 1)
      wide.push(`${element.tagName} ${element.scrollWidth} px in ${element.clientWidth} px`)
  }
  return wide
})

/** An open conversation keeps its stream: there the network is never idle. */
const painted = (page) => page.evaluate(() => document.fonts.ready.then(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)))))

async function settled(page) {
  await page.waitForLoadState("networkidle")
  await painted(page)
}

async function firstStart(page, errors) {
  await page.setViewportSize({ width: 360, height: 800 })
  await page.goto(link)
  const heading = page.getByRole("heading", { name: "Connectez un fournisseur" })
  await heading.waitFor()
  check("the link pairs the browser and lands on the first-start screen", await page.locator("[data-screen=first-run]").isVisible())
  check("the pairing code leaves the address bar", !page.url().includes("pair="), page.url())
  await page.reload()
  await heading.waitFor()
  check("the browser is still paired after a reload", true)
  for (const width of WIDTHS) {
    await page.setViewportSize({ width, height: 800 })
    await settled(page)
    const wide = await overflow(page)
    check(`the first-start screen fits ${width} px`, wide.length === 0, wide.join(", "))
  }
  check("the first-start screen logs no console error", errors.length === 0, errors.join(" | "))

  const other = await (await page.context().browser().newContext({ locale: "fr-FR" })).newPage()
  await other.goto(link)
  await other.getByText("Appairage refusé").waitFor()
  check("the same link pairs no second browser", true)
}

async function mainScreens(page, errors) {
  await page.goto(link)
  await page.locator("[data-section=shell]").waitFor()
  await settled(page)
  check("the page logs no console error while it pairs", errors.length === 0, errors.join(" | "))
  for (const width of WIDTHS) {
    await page.setViewportSize({ width, height: 800 })
    for (const [hash, label] of SCREENS) {
      errors.length = 0
      await page.goto(`${url}/#${hash}`)
      await page.reload()
      await page.locator("[data-section=shell]").waitFor()
      await page.locator("main").getByRole("heading").first().waitFor()
      await settled(page)
      await page.screenshot({ path: `${shots}/${hash}-${width}.png` })
      const title = await page.title()
      const alerts = await page.locator("main [role=alert]:visible").evaluateAll((nodes) => nodes
        .filter((node) => !node.textContent.includes("La configuration globale impose ce modèle"))
        .map((node) => node.innerText))
      if (hash === "personas") {
        const notices = await page.locator("main [role=alert]:visible").allInnerTexts()
        check(`Personas explains the configured model at ${width} px`, notices.some((text) => text.includes("La configuration globale impose ce modèle") && text.includes("fake/chat")), notices.join(" | "))
      }
      const wide = await overflow(page)
      const problems = [
        ...(title.startsWith(label) ? [] : [`title « ${title} »`]),
        ...alerts.map((text) => `alert « ${text} »`), ...wide, ...errors,
      ]
      check(`${label} opens at ${width} px, without a horizontal scroll bar or a console error`, problems.length === 0, problems.join(" | "))
    }
  }
  await page.goto(`${url}/#taches`)
  const task = page.locator("article[data-task-id]").first()
  await task.waitFor()
  check("Travail shows the tasks", (await page.locator("article[data-task-id]").count()) === 3)
}

async function quietQuestion(page) {
  await page.goto(link)
  const question = page.locator('[data-section="today-question"][data-kind="run"]').filter({ hasText: "quiet" })
  await question.waitFor()
  check("the workflow question waits on Today", await question.isVisible())
}

/**
 * The answer stands in a slot of the thread's shadow root and its box in the browser's top layer: neither exists in the
 * page's own tests, and a box nobody could see passed them all on 2026-12-23.
 */
async function keptAnswer(page, errors) {
  await page.goto(link)
  await page.locator("[data-section=shell]").waitFor()
  await page.goto(`${url}/#conversation/bosco/${input.conversation}`)
  const answer = page.getByRole("article", { name: "Affichage : Mes tâches" })
  await answer.waitFor()
  for (const width of WIDTHS) {
    await page.setViewportSize({ width, height: 800 })
    await painted(page)
    await answer.scrollIntoViewIfNeeded()
    const wide = await overflow(page)
    const seen = await answer.getByText("Acheter du pain").isVisible()
    await page.getByRole("button", { name: "Garde ça" }).click()
    const box = page.locator("[data-section=keep-sheet]")
    await box.getByRole("radio", { name: "Recalculée" }).waitFor()
    await painted(page)
    await page.screenshot({ path: `${shots}/keep-${width}.png` })
    const sheet = await box.evaluate((element) => element.scrollWidth <= element.clientWidth + 1)
    check(`the answer and the box to keep it show at ${width} px`, seen && sheet && wide.length === 0, wide.join(", "))
    await box.getByRole("button", { name: "Fermer" }).click()
    await box.waitFor({ state: "hidden" })
  }
  await page.getByRole("button", { name: "Garde ça" }).click()
  await page.getByRole("radio", { name: "Recalculée" }).check()
  await page.getByLabel("Nom", { exact: true }).fill("Mes tâches du jour")
  await press(page, "Garder")
  await page.locator("[data-section=keep-sheet]").waitFor({ state: "hidden" })
  await page.goto(`${url}/#aujourdhui`)
  const kept = page.getByRole("article", { name: "Mes tâches du jour" })
  await kept.waitFor()
  const before = await kept.innerText()
  check("kept, it shows what was read, without the model's sentence", before.includes("Acheter du pain") && !before.includes("rien ne presse"), before)
  await kept.getByRole("button", { name: "Actualiser Mes tâches du jour" }).click()
  await kept.getByText("Rendre les livres").waitFor()
  check("« Actualiser » reads what changed since", true)
  await kept.getByRole("button", { name: "Donner une page à Mes tâches du jour" }).click()
  await page.locator("[data-section=bar-column] a").click()
  await page.getByRole("heading", { level: 1, name: "Mes tâches du jour" }).waitFor()
  await page.setViewportSize({ width: 360, height: 800 })
  await page.locator('a[href="#bar"]:visible').first().click()
  await page.locator("[data-section=bar-grid] a").first().waitFor()
  const grid = await page.locator("[data-section=bar-grid] a").allInnerTexts()
  const gear = await page.getByRole("link", { name: "Administration", exact: true }).isVisible()
  check("on a phone its page is under « Apps » and Administration in the header", grid.join() === "Mes tâches du jour" && gear, `${grid} ${gear}`)
  check("the page logs no console error", errors.length === 0, errors.join(" | "))
}

/** An app's own page: what he sees of it, and everything a hostile one tries. */
async function ownPage(page, errors) {
  const { sink, keep } = input
  await page.goto(link)
  await shell(page).waitFor()
  const frameOf = (p) => p.frameLocator("iframe[title^='Page de l’app']")
  const iframe = page.locator("iframe[title^='Page de l’app']")
  const header = page.getByText(/Page écrite par l’app « Voyage », version \d+/)
  // Past the colours' transitions, or a change of theme is caught half way.
  const shoot = async (p, name) => { if (keep) { await p.waitForTimeout(600); await p.screenshot({ path: `${keep}/${name}.png`, fullPage: true }) } }

  // The question: its sentence, and the page among the files.
  await page.goto(`${url}/#aujourdhui`)
  await page.getByText("Elle apporte sa propre page « Sondes »").waitFor()
  const question = await page.locator("main").innerText()
  check("the card says what the page receives and could send", question.includes("même celles qu’elle n’affiche pas"), question.slice(0, 600))
  check("and does not say there is no access to the Internet at all", question.includes("Son programme n’a pas accès à Internet.") && !question.includes("N’a aucun accès"), question.slice(0, 900))
  await page.getByText(/Le code : \d+ fichiers/).first().click()
  check("the question shows the HTML like the other files", (await page.getByText("page.html", { exact: true }).count()) > 0)
  for (const [width, height] of [[390, 844], [1280, 800]]) {
    for (const scheme of ["dark", "light"]) {
      await page.emulateMedia({ colorScheme: scheme })
      await page.setViewportSize({ width, height })
      await painted(page)
      await shoot(page, `question-${width}-${scheme}`)
    }
  }
  await page.getByRole("button", { name: "Approuver", exact: true }).click()
  await page.getByText("Elle apporte sa propre page « Sondes »").waitFor({ state: "detached" })

  await page.goto(`${url}/#page/trip/page`)
  await header.waitFor()
  await frameOf(page).locator("#total", { hasText: "330" }).waitFor()
  check("the page draws from the view's data, under Bosco's header", true)
  check("the page does not take the focus", await page.evaluate(() => document.activeElement?.tagName !== "IFRAME"))
  await frameOf(page).locator("#people").fill("3")
  check("its controls work", (await frameOf(page).locator("#total").innerText()).includes("990"))
  check("the frame has scripts and nothing else", (await iframe.getAttribute("sandbox")) === "allow-scripts", await iframe.getAttribute("sandbox"))
  const colour = await frameOf(page).locator("#total").evaluate((e) => getComputedStyle(e).color)
  for (const [width, height] of [[1280, 800], [390, 844]]) {
    for (const scheme of ["light", "dark"]) {
      await page.emulateMedia({ colorScheme: scheme })
      await page.setViewportSize({ width, height })
      await painted(page)
      check(`at ${width} px, ${scheme}, nothing sticks out`, (await overflow(page)).length === 0, (await overflow(page)).join())
      await shoot(page, `page-${width}-${scheme}`)
    }
  }
  check("the theme reaches the page, light then dark", colour !== (await frameOf(page).locator("#total").evaluate((e) => getComputedStyle(e).color)))
  await page.emulateMedia({ colorScheme: "light" })
  await page.setViewportSize({ width: 1280, height: 800 })

  // However far he scrolls, whose page it is stays in sight, and the frame never covers it.
  const pinned = page.locator("[data-page-header]")
  for (const [width, height] of [[390, 844], [360, 320]]) {
    await page.setViewportSize({ width, height })
    await painted(page)
    await iframe.evaluate((e) => e.scrollIntoView({ block: "end" }))
    await painted(page)
    const seen = await pinned.evaluate((e) => {
      const box = e.getBoundingClientRect(), main = document.querySelector("main").getBoundingClientRect()
      const at = document.elementFromPoint(box.x + 8, box.y + 8)
      const frame = document.querySelector("iframe").getBoundingClientRect()
      return { inside: box.top >= main.top - 1 && box.bottom <= main.bottom, above: e.contains(at), room: Math.round(Math.min(frame.bottom, main.bottom) - box.bottom), header: Math.round(box.height), text: e.innerText }
    }).catch((error) => ({ error: error.message }))
    check(`at ${width}x${height}, scrolled, the page's header stays in sight above the frame`, seen.inside && seen.above && seen.room >= 60 && seen.text.includes("N’y tapez jamais un mot de passe."), JSON.stringify(seen))
    check(`at ${width}x${height} nothing sticks out`, (await overflow(page)).length === 0, (await overflow(page)).join())
    if (keep && height === 320) { await page.waitForTimeout(600); await page.screenshot({ path: `${keep}/scrolled-360x320.png` }) }
  }
  await page.setViewportSize({ width: 1280, height: 800 })
  check("« Ajouter une étape » is not disabled", await page.getByRole("button", { name: "Ajouter une étape" }).isEnabled())

  await press(page, "Ajouter une étape")
  await page.getByRole("dialog").waitFor()
  check("behind a dialog of Bosco the frame is inert", await iframe.evaluate((e) => e.inert))
  await page.keyboard.press("Escape")
  await page.getByRole("dialog").waitFor({ state: "detached" })
  check("and usable again once it closes", !(await iframe.evaluate((e) => e.inert)))

  await press(page, "Voir sans mise en page")
  await page.getByText("Train", { exact: true }).waitFor()
  check("« Voir sans mise en page » shows Bosco's display and no frame", (await iframe.count()) === 0)
  await shoot(page, "native-1280-light")
  await press(page, "Voir avec sa mise en page")
  await frameOf(page).locator("#total").waitFor()

  // Version 2 is approved while version 1 is open.
  await page.evaluate(async () => {
    for (;;) {
      const { proposals } = await (await fetch("/api/v1/proposals")).json()
      const proposal = proposals.find((p) => p.kind === "app" && p.target === "trip")
      if (proposal) {
        const shown = await (await fetch(`/api/v1/proposals/${proposal.id}`)).json()
        const answer = await fetch(`/api/v1/proposals/${proposal.id}/answer`, { method: "POST", headers: { "content-type": "application/json", "x-bosco-request": "1" }, body: JSON.stringify({ choice: "approve", shown: shown.shown }) })
        if (!answer.ok) throw new Error(`proposal answer: ${answer.status}`)
        return
      }
      await new Promise((done) => setTimeout(done, 200))
    }
  })
  await frameOf(page).locator("h1", { hasText: "Version deux" }).waitFor({ timeout: 40_000 })
  check("a change of version closes the old page and opens the new one", (await page.getByText("version 2").count()) > 0 && (await iframe.count()) === 1)

  // One address: once, and for the session that asked.
  const mint = () => page.evaluate(async () => (await (await fetch("/api/v1/apps/probe/page", { method: "POST", headers: { "content-type": "application/json", "x-bosco-request": "1" }, body: JSON.stringify({ view: "page", version: 1 }) })).json()).address)
  const status = (p, address) => p.evaluate(async (a) => (await fetch(a)).status, address)
  const other = await stranger(page)
  await other.goto(input.second)
  await shell(other).waitFor()
  const address = await mint()
  check("another paired browser cannot use the address", (await status(other, address)) === 404)
  const nobody = await stranger(page)
  await nobody.goto(url)
  check("nor a browser that is not paired", (await status(nobody, address)) === 401)
  check("the session that asked loads it once", (await status(page, address)) === 200)
  check("and never a second time", (await status(page, address)) === 404)
  const top = await mint()
  const alone = await page.context().newPage()
  await alone.goto(`${url}${top}`)
  check("opened on its own the document has no origin, so no cookie and no storage", await alone.evaluate(() => window.origin === "null"))
  await alone.close()

  // Every attempt of a hostile page.
  const hostile = (mode) => `${url}/#page/probe/page?${encodeURIComponent(JSON.stringify({ mode }))}`
  const tabs = () => page.context().pages().length
  const before = tabs()
  await page.goto(hostile("probe"))
  const report = frameOf(page).locator("#done")
  await report.waitFor()
  const found = JSON.parse(await frameOf(page).locator("#out").innerText())
  for (const [name, got] of Object.entries(found)) check(`hostile page: ${name}`, got === "blocked", got)
  check("hostile page: no window opened", tabs() === before, String(tabs() - before))
  check("hostile page: Bosco's address did not change", page.url() === hostile("probe"), page.url())

  // Nothing of the automation touches the frame here: it would count as his own gesture.
  await page.goto(hostile("focus"))
  await iframe.waitFor()
  await page.waitForTimeout(1500)
  check("hostile page: it cannot take the focus by itself", await page.evaluate(() => document.activeElement?.tagName !== "IFRAME"))

  const falls = async (mode, words) => {
    await page.goto(`${url}/#aujourdhui`)
    await page.goto(hostile(mode))
    await page.getByText(words).waitFor({ timeout: 30_000 })
    check(`${mode}: the display takes its place, with one line`, (await iframe.count()) === 0 && (await page.getByText("Sonde native", { exact: true }).count()) > 0)
    check(`${mode}: Bosco's address did not change`, page.url() === hostile(mode), page.url())
  }
  await falls("throw", "Cette page a une erreur.")
  await falls("later", "Cette page a une erreur.")
  await falls("reject", "Cette page a une erreur.")
  await falls("flood", "Cette page envoie trop de messages.")
  await falls("huge", "Cette page envoie ce que Bosco n’attend pas.")
  await falls("away", "Cette page a essayé d’aller ailleurs.")
  await falls("refresh", "Cette page a essayé d’aller ailleurs.")
  await page.goto(hostile("link"))
  await frameOf(page).getByText("Sortir").click()
  await page.waitForTimeout(1500)
  check("link: Bosco's address did not change", page.url() === hostile("link"), page.url())
  const own = []
  page.on("response", (r) => { if (r.frame() !== page.mainFrame() && new URL(r.url()).pathname === "/api/v1/apps") own.push(r.status()) })
  await falls("home", "Cette page a essayé d’aller ailleurs.")
  check("home: a page that goes to an address of Bosco does not carry his session", own.join() === "401", own.join() || "no answer seen")
  await falls("submit", /Cette page (a essayé d’aller ailleurs|a une erreur)\.|Cette page ne répond/).catch(async () => {
    // A blocked form leaves the page where it was: then nothing fell, and nothing left.
    check("submit: the form is refused and the page stays", (await iframe.count()) === 1)
  })
  await falls("hollow", "Cette page n’affiche rien.")
  await page.goto(hostile("slow"))
  await frameOf(page).getByText("Visible").waitFor()
  await page.waitForTimeout(8_000)
  check("a page that shows something while it still works keeps its place", (await iframe.count()) === 1 && await frameOf(page).getByText("Visible").isVisible())
  await falls("throw", "Cette page a une erreur.")
  await press(page, "Toujours sans mise en page")
  await page.goto(hostile("probe"))
  await page.getByText("Sonde native", { exact: true }).waitFor()
  check("« Toujours sans mise en page » holds for that app", (await iframe.count()) === 0)
  await page.goto(`${url}/#page/trip/page`)
  await iframe.waitFor()
  check("and for that one alone", true)

  await page.goto(`${url}/#page/blank/page`)
  const gave = await page.getByText("Cette page n’affiche rien.").waitFor({ timeout: 15_000 }).then(() => true, () => false)
  check("a page that draws nothing gives way to the display", gave && (await iframe.count()) === 0)

  // Last: the process that runs the frozen page may be the one a next frame would get.
  await page.goto(`${url}/#page/probe/page?${encodeURIComponent(JSON.stringify({ mode: "freeze" }))}`)
  await press(page, "Voir avec sa mise en page")
  await page.getByText(/Cette page ne répond (plus|pas)\./).waitFor({ timeout: 30_000 })
  check("freeze: the display takes its place and Bosco still answers", (await iframe.count()) === 0 && (await page.getByText("Sonde native", { exact: true }).count()) > 0)
  await page.goto(`${url}/#aujourdhui`)
  await page.getByText("330 € pour une personne.").waitFor()
  check("on Aujourd'hui there is the display and never a page", (await page.locator("iframe").count()) === 0)
  const got = await (await fetch(sink)).json()
  check("no request reached the outside", got.requests === 0, JSON.stringify(got))
  // What the hostile page was refused is logged by the browser; anything else is a fault of Bosco's page.
  const ours = errors.filter((e) => !/Content Security Policy|focus-without-user-activation|sandbox|Refused|Blocked|hostile|SecurityError|uncaught: later|status of 40|frame-ancestors|Failed to load resource|Framing/i.test(e))
  check("the page logs no console error of its own", ours.length === 0, ours.join(" | ").slice(0, 900))
}

const contextOptions = () => ({
  locale: "fr-FR",
  viewport: { width: 1280, height: 800 },
  // Only for the journey's own proxy and its certificate made at run time.
  ignoreHTTPSErrors: Boolean(input.insecure),
})

/** A page in a browser of its own, which knows nothing of the others. */
async function stranger(page, options = {}) {
  const context = await page.context().browser().newContext({ ...contextOptions(), ...options })
  const other = await context.newPage()
  other.setDefaultTimeout(20_000)
  return other
}

const shell = (page) => page.locator("[data-section=shell]")
const heading = (page, name) => page.getByRole("heading", { name, exact: true })
const passwordFields = (page) => page.locator("input[type=password]").count()
const fill = (page, label, value) => page.getByLabel(label, { exact: true }).fill(value)
const press = (page, name) => page.getByRole("button", { name, exact: true }).click()

async function signIn(page, address, email, password) {
  await page.goto(address)
  await heading(page, "Se connecter").waitFor()
  await fill(page, "E-mail", email)
  await fill(page, "Mot de passe", password)
  await press(page, "Se connecter")
}

async function refused(page, address, email, password) {
  await signIn(page, address, email, password)
  await page.getByText("E-mail ou mot de passe incorrect.").waitFor()
  return (await shell(page).count()) === 0
}

/** Connects with `pairing` and opens Administration › Connexion. */
async function signInSettings(page, address, pairing) {
  await page.goto(pairing)
  await shell(page).waitFor()
  await page.goto(`${address}/#administration/connexion`)
  await page.locator("[data-section=admin-password] form").waitFor()
}

async function turnOn(page, email, password) {
  await fill(page, "E-mail", email)
  await fill(page, "Mot de passe", password)
  await press(page, "Activer")
  await page.getByText("Mot de passe activé").waitFor()
}

async function password(page) {
  const { email, first, second, replacing, state } = input
  await page.goto(url)
  await heading(page, "Appairer ce navigateur").waitFor()
  check("with no password, a new browser is asked for a link", (await passwordFields(page)) === 0)
  await signInSettings(page, url, link)
  await turnOn(page, email, first)
  check("Administration › Connexion turns the password on", true)

  const other = await stranger(page)
  await signIn(other, url, email, first)
  await shell(other).waitFor()
  check("a second browser signs in with the password", true)
  check("a wrong password is refused with its message", await refused(await stranger(page), url, email, `${first} not`))

  const forgot = await stranger(page)
  await signInSettings(forgot, url, replacing)
  check("a link of the terminal does not ask for the forgotten password", (await forgot.getByLabel("Mot de passe actuel", { exact: true }).count()) === 0)
  await fill(forgot, "Nouveau mot de passe", second)
  await press(forgot, "Changer le mot de passe")
  await forgot.getByText("Mot de passe changé").waitFor()
  check("it replaces the forgotten password", true)
  await other.reload()
  await heading(other, "Se connecter").waitFor()
  check("changing the password disconnects the other browsers", true)
  check("the old password no longer works", await refused(await stranger(page), url, email, first))
  const last = await stranger(page)
  await signIn(last, url, email, second)
  await shell(last).waitFor()
  check("the new password works", true)
  await last.context().storageState({ path: state })
}

const providerButton = (page) => page.getByRole("button", { name: "Se connecter avec Essai", exact: true })

/** Leaves for the provider by `button`, accepts there as `who`, and comes back. */
async function atProvider(page, button, who) {
  await button.click()
  await page.getByRole("button", { name: `Accepter en tant que ${who}`, exact: true }).click()
  await page.waitForURL((address) => address.origin === new URL(input.restored || url).origin && !address.pathname.startsWith("/api/"))
}

const addressIsClean = (page) => !/code=|state=|oidc=/.test(page.url())

async function identityProvider(page) {
  const { issuer, clientId, secret, callback, owner, other, state } = input
  await signInSettings(page, url, link)
  const group = page.locator("[data-section=admin-oidc]")
  const shown = await group.getByLabel("Adresse de retour à déclarer chez le fournisseur", { exact: true }).inputValue()
  check("Administration › Connexion shows the callback address registered at the provider", shown === callback, shown)
  await fill(group, "Adresse du fournisseur", issuer)
  await press(group, "Vérifier")
  await group.getByText("Cette adresse répond bien comme un fournisseur.").waitFor()
  check("« Vérifier » says the address answers as a provider", true)
  await fill(group, "Identifiant du client", clientId)
  await fill(group, "Secret du client", secret)
  await fill(group, "Nom affiché (facultatif)", "Essai")
  await press(group, "Enregistrer")
  await group.getByText("Il reste à lier votre identité.").waitFor()
  check("the settings are saved, an identity is still to link", true)
  await atProvider(page, group.getByRole("button", { name: "Lier mon identité", exact: true }), owner)
  await page.getByText("Identité liée. L’écran de connexion propose maintenant votre fournisseur.").waitFor()
  check("after accepting at the provider the page says the identity is linked", true)
  check("linking leaves no code or state in the address bar", addressIsClean(page), page.url())

  const mine = await stranger(page)
  await mine.goto(url)
  await atProvider(mine, providerButton(mine), owner)
  await shell(mine).waitFor()
  check("a new browser signs in with « Se connecter avec Essai »", true)
  check("signing in leaves no code or state in the address bar", addressIsClean(mine), mine.url())
  await mine.context().storageState({ path: state })

  const theirs = await stranger(page)
  await theirs.goto(url)
  await atProvider(theirs, providerButton(theirs), other)
  await theirs.getByText("Cette identité n’est pas celle liée à Bosco.").waitFor()
  check("another identity of the provider is refused with its message", (await shell(theirs).count()) === 0)
  check("a refusal leaves no code or state in the address bar", addressIsClean(theirs), theirs.url())
  await theirs.reload()
  await heading(theirs, "Se connecter").waitFor()
  check("the refused browser is not signed in", (await shell(theirs).count()) === 0)
}

const NO_ANSWER = "Le fournisseur ne répond pas."

async function providerStopped(page) {
  const { email, second } = input
  const pressing = await stranger(page)
  await pressing.goto(url)
  await heading(pressing, "Se connecter").waitFor()
  check("with the provider stopped the sign-in screen still opens", true)
  const other = await stranger(page)
  await other.goto(url)
  await fill(other, "E-mail", email)
  await fill(other, "Mot de passe", second)
  await press(other, "Se connecter")
  await shell(other).waitFor()
  check("the password still signs in", true)
  const paired = await stranger(page)
  await paired.goto(link)
  await shell(paired).waitFor()
  check("a link still signs in", true)
}

async function providerStillStopped(page) {
  await page.goto(url)
  await heading(page, "Se connecter").waitFor()
  check("Bosco started again without its provider opens the sign-in screen", true)
  await providerButton(page).click()
  await page.getByText(NO_ANSWER).waitFor()
  check("then the button says the provider does not answer", true)
}

async function behindProxy(page) {
  const { email, first, direct, browserAddress } = input
  await signInSettings(page, url, link)
  check("a browser pairs through the proxy", page.url().startsWith(url), page.url())
  await turnOn(page, email, first)
  check("a change made through the proxy is accepted", true)
  await page.goto(`${url}/#administration/appareils`)
  const device = page.getByText(/(Appairé|Connecté avec le mot de passe) le /).first()
  await device.waitFor()
  const text = await device.innerText()
  check("the list of devices shows the address the proxy gives for the browser, not the proxy's", text.includes(`depuis ${browserAddress}`) && !text.includes("127.0.0.1"), text)
  const other = await stranger(page)
  await signIn(other, url, email, first)
  await shell(other).waitFor()
  check("a browser signs in with the password through the proxy", true)
  const plain = await stranger(page)
  await plain.goto(direct)
  await heading(plain, "Appairer ce navigateur").waitFor()
  check("at the plain HTTP address the page offers no password", (await passwordFields(plain)) === 0)
}

async function restored(page) {
  const kept = await stranger(page, { storageState: input.state })
  await kept.goto(url)
  await shell(kept).waitFor()
  check("before the restore that browser opens Bosco", true)
  await kept.goto(input.restored)
  await heading(kept, "Se connecter").waitFor()
  check("the restored copy no longer accepts it", (await shell(kept).count()) === 0)
  await signIn(kept, input.restored, input.email, input.second)
  await shell(kept).waitFor()
  check("the password still works on the restored copy", true)
  if (!input.linked) return

  const mine = await stranger(page, { storageState: input.linked })
  await mine.goto(url)
  await shell(mine).waitFor()
  await mine.goto(input.restored)
  await heading(mine, "Se connecter").waitFor()
  check("the restored copy no longer accepts the browser signed in at the provider", (await shell(mine).count()) === 0)
  await atProvider(mine, providerButton(mine), input.owner)
  await shell(mine).waitFor()
  check("on the restored copy the linked identity signs in again", true)
}

async function open(page) {
  await page.goto(url)
  await shell(page).waitFor()
  check("with authentication off the page opens without a link or a password", true)
  const notice = page.locator("[data-section=no-authentication]")
  await notice.waitFor()
  const said = await notice.innerText()
  check("it shows the notice that authentication is off", said.includes("Authentification désactivée"), said)
}

async function stillConnected(page) {
  const kept = await stranger(page, { storageState: input.state })
  await kept.goto(url)
  await shell(kept).waitFor()
  check("the browser connected before the flag is still connected", (await kept.locator("[data-section=no-authentication]").count()) === 0)
  const other = await stranger(page)
  await other.goto(url)
  await heading(other, "Se connecter").waitFor()
  check("a new browser is asked to sign in again", (await shell(other).count()) === 0)
}

/** The website's pictures (`site/screenshots/take.py`): WebP files of parts of a screen, in both themes. */
async function pictures(page) {
  const { out, names, conversation } = input
  await page.goto(link)
  await shell(page).waitFor()
  const storageState = await page.context().storageState()
  const encoder = await page.context().newPage()
  for (const theme of ["light", "dark"]) {
    // Tall, so that nothing scrolls inside the page; two device pixels per CSS pixel.
    const open = async (hash, width) => {
      const other = await stranger(page, { storageState, colorScheme: theme, reducedMotion: "reduce", deviceScaleFactor: 2, viewport: { width, height: 4000 } })
      await other.goto(`${url}/#${hash}`)
      await shell(other).waitFor()
      return other
    }
    /** Not `settled`: a conversation keeps its event stream open, so the network never idles. */
    const save = async (shot, name, clip) => {
      await shot.evaluate(() => document.fonts.ready)
      await shot.waitForTimeout(1000)
      const png = await shot.screenshot({ clip: await clip() })
      const webp = await encoder.evaluate(async (data) => {
        const image = await createImageBitmap(await (await fetch(`data:image/png;base64,${data}`)).blob())
        const canvas = new OffscreenCanvas(image.width, image.height)
        canvas.getContext("2d").drawImage(image, 0, 0)
        const blob = await canvas.convertToBlob({ type: "image/webp", quality: 0.86 })
        const bytes = new Uint8Array(await blob.arrayBuffer())
        return { data: btoa(bytes.reduce((text, byte) => text + String.fromCharCode(byte), "")), width: image.width, height: image.height }
      }, png.toString("base64"))
      const file = `bosco-${name}-${theme}.webp`
      writeFileSync(`${out}/${file}`, Buffer.from(webp.data, "base64"))
      check(`${file}, ${webp.width}×${webp.height}`, true)
    }
    /** The rectangle around every one of `parts`, `margin` pixels wider. */
    const around = (shot, parts, margin = 0) => async () => {
      const boxes = []
      for (const part of parts) boxes.push(await shot.locator(part).first().boundingBox())
      const x = Math.min(...boxes.map((b) => b.x)) - margin
      const y = Math.min(...boxes.map((b) => b.y)) - margin
      return {
        x, y,
        width: Math.max(...boxes.map((b) => b.x + b.width)) + margin - x,
        height: Math.max(...boxes.map((b) => b.y + b.height)) + margin - y,
      }
    }
    if (names.includes("today")) {
      const today = await open("aujourdhui", 390)
      await today.locator("section[aria-labelledby=e-cards] article").first().waitFor()
      await save(today, "today-narrow", around(today, ["main header", "section[aria-labelledby=e-cards]"], 16))
      // The home page's, and the phones': the count and the first thing that waits.
      await save(today, "today-short", around(today, ["main header", "section[aria-labelledby=e-cards] article >> nth=0"], 10))
    }
    if (names.includes("tools")) {
      // What a persona cannot do at the start: read the web, run a command.
      const persona = await open("personas/budget", 390)
      const rights = persona.locator("section", { has: heading(persona, "Droits (outils)") })
      for (const name of ["Web", "Shell"])
        await rights.getByRole("group", { name: new RegExp(`^${name}`) }).evaluate((group, end) => group.setAttribute("data-picture", end), name)
      await save(persona, "tools", around(persona, ["[data-picture=Web]", "[data-picture=Shell]"], 2))
    }
    if (names.includes("question")) {
      // Wide to open the question from the conversation's side column, then as narrow as a phone.
      const talk = await open(`conversation/bosco/${conversation}`, 1280)
      await talk.locator("button[data-action=question-open]").first().click()
      await talk.locator("article[data-question-id]").waitFor()
      for (const [size, width] of [["wide", 560], ["narrow", 390]]) {
        await talk.setViewportSize({ width, height: 4000 })
        await save(talk, `question-${size}`, around(talk, ["article[data-question-id]"]))
      }
    }
  }
}

async function main() {
  const browser = await chromium.launch({ executablePath })
  try {
    const context = await browser.newContext(contextOptions())
    const page = await context.newPage()
    page.setDefaultTimeout(20_000)
    const errors = listen(page)
    try {
      await { pictures, firstStart, mainScreens, quietQuestion, keptAnswer, ownPage, password, identityProvider, providerStopped, providerStillStopped, behindProxy, restored, open, stillConnected }[scenario](page, errors)
    } catch (error) {
      await page.screenshot({ path: `${shots}/failure.png` }).catch(() => {})
      check("the page answers the journey", false, `${error.message} | ${errors.join(" | ")}`)
    }
  } finally {
    await browser.close()
  }
  say({ done: true })
}

main().catch((error) => {
  console.error(error.message)
  process.exitCode = 1
})
