const {deflateSync, crc32} = require("node:zlib")
const {mkdirSync, writeFileSync} = require("node:fs")
const {dirname, resolve} = require("node:path")

function chunk(type, bytes) {
  const block = Buffer.alloc(bytes.length + 12)
  block.writeUInt32BE(bytes.length)
  block.write(type, 4)
  bytes.copy(block, 8)
  block.writeUInt32BE(crc32(block.subarray(4, -4)), block.length - 4)
  return block
}

function rgb(color, draw) {
  if (typeof color === "string" && /^#?[0-9a-f]{6}$/i.test(color)) {
    const n = parseInt(color.slice(-6), 16)
    return [n >> 16, (n >> 8) & 255, n & 255]
  }
  if ((Array.isArray(color) || ArrayBuffer.isView(color)) &&
      Number.isFinite(color[0]) && Number.isFinite(color[1]) && Number.isFinite(color[2])) return color
  const reason = color == null ? "Missing" : "Invalid"
  const where = draw.name === "line" ? " after the line width" : ""
  const problem = new TypeError(`${reason} color in ${draw.name}(). Pass RRGGBB or [r,g,b]${where}.`)
  Error.captureStackTrace(problem, draw)
  throw problem
}

module.exports = function raster(width, height) {
  if (![width, height].every(n => Number.isSafeInteger(n) && n > 0) || width * height > 32e6) {
    throw new RangeError("Expected positive integer dimensions up to 32 megapixels")
  }
  const pixels = new Uint8ClampedArray(3 * width * height)
  function blend(x, y, c, a) {
    const i = 3 * (y * width + x)
    for (let k = 0; k < 3; k++) pixels[i+k] += (c[k] - pixels[i+k]) * a
  }
  function pixel(x, y, color, a=1) {
    if (x >= 0 && y >= 0 && x < width && y < height) blend(Math.floor(x), Math.floor(y), rgb(color, pixel), a)
  }
  function span(y, left, right, c, a) {
    const end = Math.min(width, Math.ceil(right))
    for (let x = Math.max(0, Math.ceil(left)); x < end; x++) blend(x, y, c, a)
  }
  function rect(x, y, w, h, color, a=1) {
    const c = rgb(color, rect)
    for (let j = Math.max(0, Math.ceil(y)); j < Math.min(height, y+h); j++) span(j, x, x+w, c, a)
  }
  function gradient(top, bottom=top) {
    const p = rgb(top, gradient), q = rgb(bottom, gradient)
    for (let y = 0; y < height; y++) {
      const t = y / Math.max(1, height-1)
      span(y, 0, width, p.map((v,i) => v + (q[i]-v)*t), 1)
    }
  }
  function oval(x, y, rx, ry, color, a=1) {
    if (rx <= 0 || ry <= 0) return
    const c = rgb(color, oval)
    for (let j = Math.max(0, Math.ceil(y-ry)); j < Math.min(height, y+ry); j++) {
      const dx = rx * Math.sqrt(Math.max(0, 1 - ((j-y)/ry)**2))
      span(j, x-dx, x+dx, c, a)
    }
  }
  function poly(points, color, a=1) {
    const c = rgb(color, poly)
    let start = height, end = 0
    for (const [,y] of points) {
      start = Math.min(start, y)
      end = Math.max(end, y)
    }
    for (let y = Math.max(0, Math.ceil(start)); y < Math.min(height, end); y++) {
      const hits = []
      for (let i = 0, k = points.length-1; i < points.length; k=i++) {
        const [x0,y0] = points[k], [x1,y1] = points[i]
        if ((y0 > y) !== (y1 > y)) hits.push(x0 + (x1-x0)*(y-y0)/(y1-y0))
      }
      hits.sort((a,b) => a-b)
      for (let i = 1; i < hits.length; i+=2) span(y, hits[i-1], hits[i], c, a)
    }
  }
  function line(x0, y0, x1, y1, thickness, color, a=1) {
    if (arguments.length <= 6 && typeof thickness !== "number" &&
        (color === undefined || (Number.isFinite(color) && color >= 0 && color <= 1))) {
      a = color ?? 1
      color = thickness
      thickness = 1
    }
    color = rgb(color, line)
    const dx = x1-x0, dy = y1-y0, len = Math.hypot(dx,dy)
    if (!len) return oval(x0,y0,thickness/2,thickness/2,color,a)
    const u = -dy*thickness/(2*len), v = dx*thickness/(2*len)
    poly([[x0+u,y0+v],[x1+u,y1+v],[x1-u,y1-v],[x0-u,y0-v]],color,a)
  }
  function save(file, grain=0) {
    const header = Buffer.alloc(13)
    header.writeUInt32BE(width)
    header.writeUInt32BE(height,4)
    header[8] = 8
    header[9] = 2
    const stride = 3 * width + 1
    const rows = Buffer.alloc(stride * height)
    let seed = 1
    for (let y = 0; y < height; y++) {
      let dest = y * stride + 1
      let src = y * width * 3
      for (let x = 0; x < width; x++) {
        seed = (Math.imul(1664525,seed) + 1013904223) >>> 0
        const delta = Math.round((seed / 2147483648 - 1) * grain)
        for (let i = 0; i < 3; i++) rows[dest++] = Math.max(0,Math.min(255,pixels[src++]+delta))
      }
    }
    mkdirSync(dirname(file), {recursive:true})
    writeFileSync(file, Buffer.concat([Buffer.from("89504e470d0a1a0a","hex"),chunk("IHDR",header),
      chunk("IDAT",deflateSync(rows)),chunk("IEND",Buffer.alloc(0))]))
    return resolve(file)
  }
  return {pixels, pixel, rect, gradient, oval, poly, line, save}
}
