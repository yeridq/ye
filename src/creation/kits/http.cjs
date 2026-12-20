const {createServer} = require("node:http")
const {once} = require("node:events")
const {readFile, realpath} = require("node:fs/promises")
const path = require("node:path")

function json(res, value, status = 200) {
  res.writeHead(status, {"Content-Type": "application/json; charset=utf-8"})
  res.end(JSON.stringify(value))
}

async function body(req, limit = 65536) {
  const chunks = []
  let size = 0
  for await (const chunk of req) {
    if ((size += chunk.length) > limit) throw Object.assign(new Error("Payload too large"), {status: 413})
    chunks.push(chunk)
  }
  try { return JSON.parse(Buffer.concat(chunks).toString()) }
  catch { throw Object.assign(new Error("Invalid JSON"), {status: 400}) }
}

const types = {html:"text/html", css:"text/css", js:"text/javascript", svg:"image/svg+xml", ico:"image/x-icon", png:"image/png", jpg:"image/jpeg", webp:"image/webp", json:"application/json"}

function server(api, dir = path.join(__dirname, "public")) {
  return createServer(async (req, res) => {
    try {
      const url = new URL(req.url, "http://localhost")
      if (url.pathname.startsWith("/api/")) return await api(req, res, url)
      if (!["GET", "HEAD"].includes(req.method)) return json(res, {error:"Method not allowed"}, 405)
      const name = url.pathname === "/" ? "index.html" : decodeURIComponent(url.pathname.slice(1))
      const root = await realpath(dir)
      const file = await realpath(path.join(root, name))
      const rel = path.relative(root, file)
      if (rel.startsWith("..") || path.isAbsolute(rel)) return json(res, {error:"Not found"}, 404)
      const data = await readFile(file)
      res.writeHead(200, {"Content-Type": types[path.extname(file).slice(1)] || "application/octet-stream", "X-Content-Type-Options":"nosniff"})
      res.end(data)
    } catch (err) {
      if (res.headersSent) return res.destroy()
      if (err.code === "ENOENT" && req.url === "/favicon.ico") return res.writeHead(204).end()
      const code = err.status || (err.code === "ENOENT" ? 404 : err instanceof URIError ? 400 : 500)
      json(res, {error: err.status ? err.message : "Request failed"}, code)
    }
  })
}

async function smoke(app, check) {
  app.listen(0, "127.0.0.1")
  await once(app, "listening")
  try {
    return await check("http://127.0.0.1:" + app.address().port)
  } finally {
    await new Promise(resolve => {
      app.close(resolve)
      app.closeAllConnections()
    })
  }
}

const checking = process.argv.includes("--check")

function fail(status, message) {
  if (!Number.isInteger(status) || status < 400 || status > 599) throw new RangeError("Expected HTTP status 400..599")
  throw Object.assign(new Error(message || "Request rejected"), {status})
}

function endpoint(label, request = false) {
  const match = /^([A-Z]+) (\/api\/[^\s#]+)$/.exec(label)
  if (!match || (!request && match[2].includes("?"))) throw new Error("Use METHOD /api/path, got " + label)
  return match.slice(1)
}

async function verifySite(app, check, dir) {
  const assert = require("node:assert/strict")
  const {readdir} = require("node:fs/promises")
  const {Script} = require("node:vm")
  const scripts = process.argv.slice(process.argv.indexOf("--check") + 1)
  for (const file of scripts) new Script(await readFile(file, "utf8"), {filename:file})
  let assets = 0, requests = 0
  await smoke(app, async base => {
    async function visit(folder, url) {
      for (const entry of await readdir(folder, {withFileTypes:true})) {
        if (entry.name.startsWith(".")) continue
        const name = url + "/" + encodeURIComponent(entry.name)
        if (entry.isDirectory()) await visit(path.join(folder, entry.name), name)
        if (!entry.isFile()) continue
        const response = await fetch(base + (name === "/index.html" ? "/" : name))
        await response.arrayBuffer()
        assert.equal(response.status, 200, name)
        assets++
      }
    }
    await visit(dir, "")
    if (!(await fetch(base + "/", {method:"HEAD"})).ok) throw new Error("Missing public/index.html")
    if (check) await check(async (label, value, expected) => {
      const [method, route] = endpoint(label, true)
      if (!["POST","PUT","PATCH"].includes(method)) {
        if (expected === undefined && (value === "4xx" || Number.isInteger(value))) expected = value
        else if (value != null) throw new TypeError(method + " expects a status code as its second argument")
        value = undefined
      }
      const reply = await fetch(base + route, {method, headers:{"Content-Type":"application/json"},
        body:JSON.stringify(value), redirect:"error"})
      const data = await reply.json()
      const valid = expected === undefined ? reply.ok : expected === "4xx" ?
        reply.status >= 400 && reply.status < 500 : reply.status === expected
      assert.ok(valid, label + " expected " + (expected ?? "2xx") + ", got " + reply.status + " " + JSON.stringify(data).slice(0,200))
      requests++
      return data
    }, assert)
  })
  console.log(`OK · files ${assets} · API checks ${requests} · scripts parsed ${scripts.length}`)
}

function site(owner, routes, check) {
  const dir = path.join(__dirname, "public")
  const handlers = Object.entries(routes).map(([label, handler]) => {
    const [method, route] = endpoint(label)
    if (typeof handler !== "function") throw new TypeError("Expected a handler for " + label)
    const parts = route.split("/")
    return {method, parts, handler, params:parts.filter(p => p.startsWith(":")).length}
  }).sort((a, b) => a.params - b.params)
  const app = server(async (req, res, url) => {
    const segments = url.pathname.split("/").map(decodeURIComponent)
    for (const {method, parts, handler} of handlers) {
      if (method !== req.method || parts.length !== segments.length) continue
      const params = Object.create(null)
      if (!parts.every((p, i) => {
        if (!p.startsWith(":")) return p === segments[i]
        params[p.slice(1)] = segments[i]
        return segments[i].length > 0
      })) continue
      const input = ["POST","PUT","PATCH"].includes(method) ? await body(req) : undefined
      const result = await handler(input, params, url)
      return json(res, result === undefined ? null : result)
    }
    fail(404, "Not found")
  }, dir)
  owner.exports = app
  if (require.main === owner) {
    if (checking) verifySite(app, check, dir).catch(err => { console.error(err); process.exitCode = 1 })
    else app.listen(Number(process.env.PORT || 3000), "127.0.0.1")
  }
  return app
}

module.exports = {body, json, server, smoke, site, fail, checking}
