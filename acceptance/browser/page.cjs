// Drives the assistant's page in a real Chromium. Reads one JSON argument, prints one JSON line per
// check (`{name, ok, detail}`), then `{done: true}`: a run cut off before that line is a failure.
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

async function settled(page) {
  await page.waitForLoadState("networkidle")
  await page.evaluate(() => document.fonts.ready.then(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)))))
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
      const alerts = await page.locator("main [role=alert]:visible").allInnerTexts()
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
  check("Travail shows the seeded tasks", (await page.locator("article[data-task-id]").count()) === 3)
  await page.goto(`${url}/#workflows`)
  await page.getByText("demo-releve-matin").first().waitFor()
  check("Workflows shows a seeded workflow", true)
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
  check("before the restore that browser opens the assistant", true)
  await kept.goto(input.restored)
  await heading(kept, "Se connecter").waitFor()
  check("the restored assistant no longer accepts it", (await shell(kept).count()) === 0)
  await signIn(kept, input.restored, input.email, input.second)
  await shell(kept).waitFor()
  check("the password still works on the restored assistant", true)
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

async function main() {
  const browser = await chromium.launch({ executablePath })
  try {
    const context = await browser.newContext(contextOptions())
    const page = await context.newPage()
    page.setDefaultTimeout(20_000)
    const errors = listen(page)
    try {
      await { firstStart, mainScreens, password, behindProxy, restored, open, stillConnected }[scenario](page, errors)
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
