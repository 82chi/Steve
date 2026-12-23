import { execFileSync } from 'node:child_process'
import { readFileSync, readdirSync, existsSync, writeFileSync } from 'node:fs'
import { basename, dirname, join } from 'node:path'

const target = 'x86_64-pc-windows-msvc'
const cargo = JSON.parse(execFileSync('cargo', [
  'metadata', '--locked', '--offline', '--format-version', '1',
  '--filter-platform', target, '--manifest-path', 'src-tauri/Cargo.toml',
], { encoding: 'utf8', maxBuffer: 32 * 1024 * 1024 }))
const nodes = new Map(cargo.resolve.nodes.map(node => [node.id, node]))
const runtime = new Set()
function visit(id) {
  if (runtime.has(id)) return
  runtime.add(id)
  for (const dependency of nodes.get(id).deps) {
    if (dependency.dep_kinds.some(kind => kind.kind === null)) visit(dependency.pkg)
  }
}
visit(cargo.resolve.root)
const rust = cargo.packages
  .filter(pkg => runtime.has(pkg.id) && pkg.id !== cargo.resolve.root)
  .map(pkg => ({
    name: pkg.name, version: pkg.version, license: pkg.license,
    directory: dirname(pkg.manifest_path), licenseFile: pkg.license_file,
  }))
const npm = Object.entries(JSON.parse(readFileSync('package-lock.json', 'utf8')).packages)
  .filter(([path, pkg]) => path && !pkg.dev && existsSync(join(path, 'package.json')))
  .map(([directory, locked]) => {
    const pkg = JSON.parse(readFileSync(join(directory, 'package.json'), 'utf8'))
    return { name: pkg.name, version: locked.version, license: pkg.license, directory }
  })

const licensePath = /^(licen[cs]e|notice|copying|copyright)(?:[_.-].*)?$/i
const missing = []
const sections = ['Steve for Windows — Third-party notices', 'Licenses and notices for Windows Rust runtime dependencies, frontend npm dependencies, and the NSIS installer framework.']
function add(name, list) {
  sections.push(name)
  for (const pkg of list.sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version))) {
    const files = new Set(readdirSync(pkg.directory, { withFileTypes: true })
      .filter(entry => entry.isFile() && licensePath.test(entry.name)).map(entry => entry.name))
    if (pkg.licenseFile) files.add(pkg.licenseFile)
    const texts = [...files].sort().map(file =>
      basename(file) + '\n' + readFileSync(join(pkg.directory, file), 'utf8').trim())
    const label = pkg.name + ' ' + pkg.version + ' — ' + (pkg.license || 'see included license')
    const fallback = join('src-tauri/windows/third-party', pkg.name + '-' + pkg.version + '.txt')
    if (!texts.length && existsSync(fallback)) texts.push(readFileSync(fallback, 'utf8').trim())
    if (!texts.length) missing.push(label)
    sections.push(label, ...texts)
    if (pkg.name === 'selectors') {
      sections.push('Corresponding MPL 2.0 source, selectors 0.38.0: https://static.crates.io/crates/selectors/selectors-0.38.0.crate')
    }
  }
}
add('RUST', rust)
add('NPM', npm)
sections.push('INSTALLER FRAMEWORK', 'NSIS', readFileSync(process.argv[2], 'utf8').trim())
sections.push('Tauri NSIS utilities 0.5.3 — Apache-2.0 / MIT')
for (const name of ['LICENSE_APACHE-2.0', 'LICENSE_MIT']) {
  sections.push(readFileSync(join('src-tauri/windows/third-party', 'nsis-tauri-utils-0.5.3-' + name + '.txt'), 'utf8').trim())
}
sections.push('The WebView2 Runtime is installed separately. See https://learn.microsoft.com/microsoft-edge/webview2/concepts/distribution')
writeFileSync('src-tauri/THIRD-PARTY-NOTICES.txt', sections.join('\n\n') + '\n')
console.log(JSON.stringify({ rust: rust.length, npm: npm.length, missing }, null, 2))
if (missing.length) process.exitCode = 1
