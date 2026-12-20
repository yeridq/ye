import {spawn} from "node:child_process"
import {existsSync, mkdirSync, readFileSync, writeFileSync} from "node:fs"
import {dirname, join, resolve} from "node:path"
import {pathToFileURL} from "node:url"
import {setTimeout as delay} from "node:timers/promises"

const [config, summary] = process.argv.slice(2)
const {target, view, screenshot, html_only} = JSON.parse(readFileSync(config, "utf8"))
const url = /^https?:\/\//.test(target) ? target : pathToFileURL(resolve(target)).href
async function staticCheck(reason) {
  let html
  if (url.startsWith("file:")) {
    html = readFileSync(target, "utf8")
  } else {
    const response = await fetch(url, {redirect:"error", signal:AbortSignal.timeout(8000)})
    if (!response.ok || !/text\/html/i.test(response.headers.get("content-type") || "")) {
      throw Error("Expected HTML, got HTTP " + response.status)
    }
    html = await response.text()
  }
  if (!html.trim()) throw Error("Empty HTML")
  const data = {mode:"static", reason, bytes:Buffer.byteLength(html),
    title:/<title\b[^>]*>\s*[^<\s]/i.test(html),
    viewport:/<meta\b[^>]*\bname\s*=\s*["']?viewport\b/i.test(html),
    scripts:(html.match(/<script\b/gi)||[]).length, images:(html.match(/<img\b/gi)||[]).length}
  const message = JSON.stringify(data)
  writeFileSync(summary, message)
  console.log(message)
}
if (html_only) {
  await staticCheck("requested")
  process.exit(0)
}
const defaults = ["ProgramFiles","ProgramFiles(x86)","LOCALAPPDATA"].filter(k => process.env[k]).flatMap(k =>
  ["Google/Chrome/Application/chrome.exe","Microsoft/Edge/Application/msedge.exe"].map(p => join(process.env[k], p)))
const browser = process.env.YE_CHROME || [...defaults, "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser"].find(existsSync)
if (!browser || !existsSync(browser)) {
  if (screenshot) throw Error("Screenshot unavailable. Install Chrome or set YE_CHROME.")
  await staticCheck("browser unavailable")
  process.exit(0)
}
const profile = join(dirname(config), "browser")
const proc = spawn(browser, ["--headless=new", "--disable-background-networking", "--disable-extensions",
  "--no-first-run", "--no-default-browser-check", "--remote-debugging-port=0",
  "--user-data-dir=" + profile, "about:blank"], {stdio:"ignore", windowsHide:true})
let launchError
proc.on("error", err => { launchError = err })
const pending = new Map()
let socket, next = 0, sessionId, loaded, failed = 0, errors = 0
const ready = new Promise(resolve => { loaded = resolve })
function send(method, params = {}, session = sessionId) {
  return new Promise((resolve, reject) => {
    const id = ++next
    pending.set(id, {resolve, reject})
    socket.send(JSON.stringify({id, method, params, sessionId: session}))
  })
}

async function inspect() {
  const portFile = join(profile, "DevToolsActivePort")
  while (!existsSync(portFile)) {
    if (launchError || proc.exitCode !== null) {
      const reason = "browser startup failed (" + (launchError?.code ?? proc.exitCode) + ")"
      if (screenshot) throw Error(reason + ". No screenshot. Run capture on a browser-capable host or use --static for HTML only.")
      return await staticCheck(reason)
    }
    await delay(40)
  }
  const [port, endpoint] = readFileSync(portFile, "utf8").trim().split(/\r?\n/)
  socket = new WebSocket("ws://127.0.0.1:" + port + endpoint)
  await new Promise((resolve, reject) => {
    socket.onopen = resolve
    socket.onerror = () => reject(Error("Browser connection failed"))
  })
  socket.onmessage = ({data}) => {
    const {id, result, error, method, params} = JSON.parse(data)
    if (id && pending.has(id)) {
      const request = pending.get(id)
      pending.delete(id)
      if (error) request.reject(Error(error.message))
      else request.resolve(result)
    }
    if (method === "Page.loadEventFired") loaded()
    if (method === "Network.loadingFailed" && !params.canceled) failed++
    if (method === "Network.responseReceived" && params.response.status >= 400) failed++
    if (method === "Runtime.exceptionThrown") errors++
  }
  const {targetInfos} = await send("Target.getTargets")
  const {targetId} = targetInfos.find(t => t.type === "page")
  sessionId = (await send("Target.attachToTarget", {targetId, flatten:true})).sessionId
  const {width, height} = view
  await Promise.all(["Page", "Runtime", "Network"].map(name => send(name + ".enable")))
  await send("Emulation.setDeviceMetricsOverride", {width, height, deviceScaleFactor:1, mobile:width < 650})
  const nav = await send("Page.navigate", {url})
  if (nav.errorText) throw Error(nav.errorText)
  await ready
  await delay(250)
  const measure = async () => {
    await document.fonts.ready
    const all = [...document.body.querySelectorAll("*")]
    const clipped = all.filter(el => {
      const style = getComputedStyle(el)
      return el.clientWidth > 0 && el.scrollWidth > el.clientWidth + 1 &&
        ["hidden","clip"].includes(style.overflowX) && el.textContent.trim()
    }).slice(0, 5).map(el => el.localName + (el.id ? "#" + el.id : ""))
    return {width:innerWidth, height:innerHeight, horizontalOverflow:Math.max(0, document.documentElement.scrollWidth - innerWidth),
      brokenImages:[...document.images].filter(i => i.complete && !i.naturalWidth).length, clipped,
      empty:!document.body.innerText.trim() && !document.querySelector("canvas,img,svg,video")}
  }
  const {result, exceptionDetails} = await send("Runtime.evaluate",
    {expression:"(" + measure.toString() + ")()", awaitPromise:true, returnByValue:true})
  if (exceptionDetails || !result.value) throw Error("Page measurements unavailable")
  const lines = [JSON.stringify({...result.value, failedRequests:failed, scriptErrors:errors})]
  if (screenshot) {
    const {data} = await send("Page.captureScreenshot", {format:"png"})
    mkdirSync(dirname(resolve(screenshot)), {recursive:true})
    writeFileSync(screenshot, Buffer.from(data, "base64"))
    lines.push(screenshot)
  }
  writeFileSync(summary, lines.join("\n"))
  console.log(lines.join("\n"))
}

let timer
try {
  await Promise.race([inspect(), new Promise((_, reject) => {
    timer = setTimeout(() => reject(Error("Browser inspection timed out")), 30000)
  })])
} finally {
  clearTimeout(timer)
  if (socket?.readyState === 1) {
    socket.send(JSON.stringify({id:++next, method:"Browser.close"}))
    socket.close()
  }
  for (let i = 0; i < 20 && !launchError && proc.exitCode === null; i++) await delay(50)
  if (!launchError && proc.exitCode === null) proc.kill()
}
