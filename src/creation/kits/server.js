const {server, json} = require("./http.cjs")

const app = server(async (req, res, url) => {
  if (req.method === "GET" && url.pathname === "/api/health") return json(res, {ok: true})
  json(res, {error: "Not found"}, 404)
})

if (require.main === module) app.listen(Number(process.env.PORT || 3000), "127.0.0.1", () => {
  console.log("http://127.0.0.1:" + app.address().port)
})

module.exports = app
