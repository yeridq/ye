const fs = require("node:fs")
const mode = process.argv[2]
fs.writeFileSync("server.pid", String(process.pid))
const record = text => fs.appendFileSync("server.log", text + "\n")
let incoming = Buffer.alloc(0)
function reply(request) {
  const {id, method, params} = request
  record(method)
  if (method === "exit") process.exit(0)
  if (method === "textDocument/didOpen" && mode === "push") {
    send({jsonrpc:"2.0",method:"textDocument/publishDiagnostics",params:{uri:params.textDocument.uri,version:1,diagnostics:issues}})
  }
  if (id == null) return
  const body = {jsonrpc:"2.0", id, result:null}
  if (method === "initialize") body.result = {capabilities:{referencesProvider:true}}
  if (method === "initialize" && mode === "pull") body.result.capabilities.diagnosticProvider = {}
  if (method === "textDocument/diagnostic") body.result = {kind:"full",items:issues}
  if (method === "textDocument/documentSymbol") {
    const range=(a,b)=>({start:{line:0,character:a},end:{line:0,character:b}})
    body.result=[{name:"Box",kind:5,range:range(0,22),selectionRange:range(6,9),children:[{name:"save",kind:6,range:range(12,20),selectionRange:range(12,16)}]}]
  }
  if (method === "textDocument/hover") body.result = {contents:[{language:"typescript",value:"function item()"},"sample"]}
  if (method === "textDocument/definition" || method === "textDocument/declaration")
    body.result = {uri:params.textDocument.uri,range:{start:params.position}}
  if (method === "textDocument/implementation")
    body.result = [{targetUri:params.textDocument.uri,targetSelectionRange:{start:params.position}}]
  if (method === "textDocument/rename") {
    const uri=params.textDocument.uri
    const edit={range:{start:params.position,end:{line:0,character:params.position.character+4}},newText:params.newName}
    const other = new URL("other.ts",uri).href
    const second={range:{start:{line:0,character:6},end:{line:0,character:10}},newText:params.newName}
    body.result = {changes:{[uri]:[edit],[other]:[second]}}
    if (mode==="outside") body.result.changes[new URL("../outside.ts",uri).href]=[second]
    if (mode==="overlap") body.result.changes[other].push(second)
    if (mode==="split") second.range.start.character=2
    if (mode==="move") body.result={documentChanges:[{kind:"rename",oldUri:uri,newUri:other}]}
    if (mode==="version" || mode==="document") body.result={documentChanges:[{textDocument:{uri,version:mode==="version"?2:1},edits:[edit]}]}
  }
  if (method === "shutdown" && mode === "linger") return
  if (method === "textDocument/references") {
    const at = params.position
    record(at.line + ":" + at.character)
    if (mode === "exit") process.exit(3)
    if (at.line === 1 && mode === "stall") return
    if (at.line === 1 && mode === "reject") {
      delete body.result
      body.error = {code:-32601,message:"unsupported lookup"}
    } else {
      body.result = [{uri:params.textDocument.uri,range:{start:at,end:at}}]
    }
  }
  if (method === "textDocument/prepareCallHierarchy")
    body.result = [{uri:params.textDocument.uri,name:"item",selectionRange:{start:params.position}}]
  if (method === "callHierarchy/incomingCalls")
    body.result = [{from:{...params.item,name:"invoke"},fromRanges:[]}]
  if (method === "textDocument/references" && mode==="empty") body.result=[]
  if (method === "textDocument/references" && mode==="unknown") body.result=null
  send(body)
}
const issues=[1,2].map(severity=>({severity,range:{start:{line:severity,character:2}},message:"issue "+severity}))
function send(body) {
  const raw = Buffer.from(JSON.stringify(body))
  process.stdout.write("Content-Length: " + raw.length + "\r\n\r\n")
  process.stdout.write(raw)
}
process.stdin.on("data", next => {
  incoming = Buffer.concat([incoming,next])
  for (;;) {
    const n = incoming.indexOf("\r\n\r\n")
    if (n < 0) return
    const len = Number(incoming.subarray(0,n).toString().split(":")[1])
    if (incoming.length < n+4+len) return
    const request = JSON.parse(incoming.subarray(n+4,n+4+len).toString())
    incoming = incoming.subarray(n+4+len)
    reply(request)
  }
})
