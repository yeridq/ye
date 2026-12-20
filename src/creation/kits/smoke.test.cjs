const test = require("node:test")
const assert = require("node:assert/strict")
const {smoke} = require("./http.cjs")
const app = require("./server.js")

test("home, health and private files", () => smoke(app, async base => {
  assert.equal((await fetch(base)).status, 200)
  assert.deepEqual(await (await fetch(base + "/api/health")).json(), {ok:true})
  assert.equal((await fetch(base + "/server.js")).status, 404)
  assert.ok([200, 204].includes((await fetch(base + "/favicon.ico")).status))
}))
