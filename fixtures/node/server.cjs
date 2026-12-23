const { spawn } = require('node:child_process')
const http = require('node:http')

const flags = Object.fromEntries(process.argv.slice(2).map(arg => arg.replace(/^--/, '').split('=')))
const port = Number(flags.port || 45173)
const mode = flags.mode || 'tree'
const delay = Number(flags.delay || 250)
const tag = flags.tag || 'STEVE_FIXTURE'

function spawnFixture(childMode) {
  const child = spawn(process.execPath, [__filename, '--mode=' + childMode, '--port=' + port, '--delay=' + delay, '--tag=' + tag], { stdio: 'inherit', windowsHide: true })
  child.on('exit', code => process.exit(code ?? 1))
}

console.log(tag + ' PID=' + process.pid + ' MODE=' + mode)
if (mode === 'tree') {
  console.error(tag + ' stderr: test diagnostic')
  spawnFixture('branch')
} else if (mode === 'branch') {
  spawnFixture('listener')
} else if (mode === 'fail') {
  console.error(tag + ' simulated startup error')
  process.exit(27)
} else if (mode === 'never') {
  setInterval(() => console.log(tag + ' waiting without a listener'), 800)
} else {
  setTimeout(() => {
    const server = http.createServer((req, res) => {
      if (mode === 'browser-check' && req.headers['user-agent'] && req.headers['accept']?.includes('text/html')) {
        console.log(tag + ' BROWSER_HTTP_REQUEST')
      }
      res.setHeader('Content-Type', 'text/html; charset=utf-8')
      res.end('<!doctype html><title>Steve PoC fixture</title><h1>Steve PoC local server</h1><p>Port ' + port + '</p>')
    })
    server.on('error', error => { console.error(tag + ' ' + error.message); process.exit(28) })
    server.listen(port, '127.0.0.1', () => {
      console.log('Local: http://127.0.0.1:' + port)
      if (mode === 'burst') {
        for (let index = 0; index < 2450; index++) console.log(tag + ' BURST ' + index)
        console.error(tag + ' BURST-END')
      }
      if (mode === 'outage') setTimeout(() => {
        server.close(() => setTimeout(() => server.listen(port, '127.0.0.1'), 3000))
      }, 950)
      if (mode === 'crash') setTimeout(() => { console.error(tag + ' closing unexpectedly'); process.exit(31) }, 1150)
    })
  }, delay)
}
