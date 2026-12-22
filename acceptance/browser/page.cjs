// Drives the assistant's page in a real Chromium. Reads one JSON argument, prints one JSON line per
// check (`{name, ok, detail}`), then `{done: true}`: a run cut off before that line is a failure.
const { chromium } = require("playwright-core")

const { browser: executablePath, scenario, link, url, shots } = JSON.parse(process.argv[2])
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

async function main() {
  const browser = await chromium.launch({ executablePath })
  try {
    const context = await browser.newContext({ locale: "fr-FR", viewport: { width: 1280, height: 800 } })
    const page = await context.newPage()
    page.setDefaultTimeout(20_000)
    const errors = listen(page)
    try {
      await { firstStart, mainScreens }[scenario](page, errors)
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
