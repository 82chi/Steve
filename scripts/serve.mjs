import { createReadStream } from 'node:fs'
import { stat } from 'node:fs/promises'
import { createServer } from 'node:http'
import { extname, relative, resolve, sep } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const dist = fileURLToPath(new URL('../dist/', import.meta.url))
const contentTypes = {
  '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8', '.svg': 'image/svg+xml', '.jpg': 'image/jpeg',
  '.png': 'image/png', '.webp': 'image/webp',
}

export async function startPreview(port = 0) {
  await stat(resolve(dist, 'index.html'))
  const server = createServer(async (request, response) => {
    try {
      const pathname = decodeURIComponent(new URL(request.url, 'http://127.0.0.1').pathname)
      const file = resolve(dist, '.' + (pathname === '/' ? '/index.html' : pathname))
      const withinDist = relative(dist, file)
      if (!withinDist || withinDist === '..' || withinDist.startsWith('..' + sep)) {
        response.writeHead(404).end()
        return
      }
      const info = await stat(file)
      if (!info.isFile()) { response.writeHead(404).end(); return }
      response.writeHead(200, { 'Content-Type': contentTypes[extname(file)] ?? 'application/octet-stream' })
      if (request.method === 'HEAD') response.end()
      else createReadStream(file).on('error', () => response.destroy()).pipe(response)
    } catch {
      response.writeHead(404).end()
    }
  })
  await new Promise((accept, reject) => {
    server.once('error', reject)
    server.listen(port, '127.0.0.1', accept)
  })
  return { server, url: 'http://127.0.0.1:' + server.address().port }
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  try {
    const { url } = await startPreview(Number(process.argv[2] ?? '4173'))
    console.log('Steve Mock is ready at ' + url)
  } catch (error) {
    console.error('Could not start Steve Mock. Check that dist/ exists and the port is free.')
    console.error(error.message)
    process.exitCode = 1
  }
}
