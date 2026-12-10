// Browser check that the page has exactly one scroll container, the main panel: every screen (with the coordinator
// chat, and the older chat with &coord=0) at 3440x1440, 1440x900 and 390x844, banner details open, long mock content.
// Asserts document.scrollingElement.scrollHeight <= innerHeight, the document never scrolls, no element but main shows
// a vertical scrollbar (code blocks and capped boxes excepted), and the sidebar, tabs and chat header stay in place.
// Needs the dev server with its mock (npx vite --port 5191) and a `chromium` on PATH; no npm dependency.
// Usage: node scripts/scroll-check.mjs [cdp-port] [outdir] [tag]  →  <outdir>/<tag>-*.png and <tag>-report.json; exit 1 on failure.
import { spawn } from "node:child_process"
import { writeFileSync, rmSync, mkdirSync } from "node:fs"

const [port = "9371", out = "/tmp/opencode/poc-look-s14", tag = "after"] = process.argv.slice(2)
mkdirSync(out, { recursive: true })
const profile = `/tmp/opencode/chr-s14-${port}`
rmSync(profile, { recursive: true, force: true })
const chrome = spawn("chromium", ["--headless=new", "--no-sandbox", "--disable-gpu", `--remote-debugging-port=${port}`, `--user-data-dir=${profile}`, "about:blank"], { stdio: "ignore" })
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
let target
for (let i = 0; i < 50 && !target; i++) { await sleep(200); try { target = (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).find((t) => t.type === "page") } catch {} }
const ws = new WebSocket(target.webSocketDebuggerUrl)
await new Promise((r) => ws.addEventListener("open", r, { once: true }))
let id = 0
const pending = new Map()
ws.addEventListener("message", (e) => { const m = JSON.parse(e.data); if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id) } })
const send = (method, params = {}) => new Promise((r) => { const n = ++id; pending.set(n, r); ws.send(JSON.stringify({ id: n, method, params })) })
const evaluate = async (expr) => (await send("Runtime.evaluate", { expression: expr, returnByValue: true, awaitPromise: true })).result?.result?.value

const MEASURE = `(() => {
  const se = document.scrollingElement
  const box = (el) => { if (!el) return null; const b = el.getBoundingClientRect(); return { top: Math.round(b.top), bottom: Math.round(b.bottom), left: Math.round(b.left), right: Math.round(b.right), height: Math.round(b.height) } }
  const visible = (el) => { const b = el.getBoundingClientRect(); if (!b.width || !b.height) return false; const d = el.closest("details:not([open])"); return !(d && !el.matches("summary") && !el.closest("summary")) }
  const scrollbars = [...document.querySelectorAll("*")].filter((e) => {
    const cs = getComputedStyle(e)
    return /(auto|scroll)/.test(cs.overflowY) && e.scrollHeight > e.clientHeight + 1 && visible(e)
  }).map((e) => ({ el: e.tagName.toLowerCase() + (e.id ? "#" + e.id : "") + (e.className && typeof e.className === "string" ? "." + e.className.split(" ").slice(0, 3).join(".") : ""), scrollbarWidth: e.offsetWidth - e.clientWidth, intentional: e.matches("pre, textarea") || /(^| )max-h-/.test(typeof e.className === "string" ? e.className : "") }))
  const main = document.querySelector("main")
  return {
    doc: { scrollHeight: se.scrollHeight, clientHeight: se.clientHeight, innerHeight, scrollWidth: se.scrollWidth, innerWidth },
    scrollbars,
    mainScrolls: main.scrollHeight > main.clientHeight,
    nav: box(document.querySelector('nav[aria-label="Écrans"]')), tabs: box(document.querySelector('nav[aria-label="Onglets"]')),
    narrowHeader: box(document.querySelector("header.max-\\\\[760px\\\\]\\\\:flex, div > header")), banner: box(document.querySelector('aside[aria-label="Avertissement prototype"]')),
    chatHeader: box(main.querySelector("header")), composer: box(main.querySelector("form textarea")), main: box(main),
  }
})()`

const SCREENS = [["aujourdhui", ""], ["conversation", ""], ["conversation", "&coord=0"], ["taches", ""], ["mails", ""], ["workflows", ""]]
const SIZES = [["3440x1440", 3440, 1440, 1, false], ["1440x900", 1440, 900, 1, false], ["390x844", 390, 844, 2, true]]
const report = []
let failures = 0
await send("Page.enable")
for (const [size, w, h, dpr, mobile] of SIZES) {
  await send("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: dpr, mobile })
  for (const [screen, extra] of SCREENS) {
    const name = `${screen}${extra ? "-oldchat" : ""}-${size}`
    await send("Page.navigate", { url: "about:blank" })
    await sleep(200)
    await send("Page.navigate", { url: `http://127.0.0.1:5191/?mock=long${extra}#${screen}` })
    await sleep(2500)
    // The prototype banner's details expanded, the worst case for height.
    await evaluate(`(() => { const b = document.querySelector('aside[aria-label="Avertissement prototype"] button'); if (b && b.getAttribute("aria-expanded") === "false") b.click() })()`)
    await sleep(300)
    await evaluate(`document.querySelector("main").scrollTop = 0`)
    await sleep(300)
    const top = await evaluate(MEASURE)
    writeFileSync(`${out}/${tag}-${name}-top.png`, Buffer.from((await send("Page.captureScreenshot", { format: "png" })).result.data, "base64"))
    // Try to scroll everything: the main panel to its end, and the document (which must not move).
    await evaluate(`(() => { const m = document.querySelector("main"); m.scrollTop = m.scrollHeight; window.scrollTo(0, 1e6); document.scrollingElement.scrollTop = 1e6 })()`)
    await sleep(400)
    const end = await evaluate(MEASURE)
    const docScroll = await evaluate(`[window.scrollY, document.scrollingElement.scrollTop]`)
    writeFileSync(`${out}/${tag}-${name}-scrolled.png`, Buffer.from((await send("Page.captureScreenshot", { format: "png" })).result.data, "base64"))
    const unexpected = (m) => m.scrollbars.filter((s) => !s.intentional)
    const checks = {
      documentFits: top.doc.scrollHeight <= top.doc.innerHeight && end.doc.scrollHeight <= end.doc.innerHeight,
      documentDidNotScroll: docScroll[0] === 0 && docScroll[1] === 0,
      noHorizontalOverflow: top.doc.scrollWidth <= top.doc.innerWidth,
      oneScroller: unexpected(top).length <= 1 && unexpected(end).length <= 1 && unexpected(top).every((s) => s.el.startsWith("main")),
      mainScrollsLongContent: top.mainScrolls,
      navStays: JSON.stringify(top.nav) === JSON.stringify(end.nav) && JSON.stringify(top.tabs) === JSON.stringify(end.tabs) && (!end.banner || end.banner.top >= 0),
      chatHeaderVisible: !end.chatHeader || screen !== "conversation" || extra ? true : end.chatHeader.top >= end.main.top - 1,
      composerVisible: screen !== "conversation" || !end.composer || (end.composer.bottom <= h && end.composer.top >= 0),
      tabsInside: !end.tabs || end.tabs.height === 0 || end.tabs.bottom <= h,
    }
    const ok = Object.values(checks).every(Boolean)
    if (!ok) failures++
    report.push({ name, ok, checks, top, end, docScroll })
    console.log(ok ? "ok  " : "FAIL", name, ok ? "" : JSON.stringify(checks))
  }
}
writeFileSync(`${out}/${tag}-report.json`, JSON.stringify(report, null, 2))
console.log(`${report.length - failures}/${report.length} pass`)
ws.close()
chrome.kill()
process.exit(failures ? 1 : 0)
