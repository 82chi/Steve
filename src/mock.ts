import { isActive } from './domain'
import type { FolderChoice, LogEntry, Notice, Project, RepoDraft, Snapshot, SteveService } from './domain'

type Scenario = 'normal' | 'conflict' | 'failure' | 'timeout' | 'browser-failure'
interface MockOptions { scenario: Scenario; speed: number; projects: number }
type NewLog = Pick<LogEntry, 'source' | 'text' | 'tone'>

const sampleRoot = 'C:\\Sample Projects\\'
const sampleChoices: readonly FolderChoice[] = [
  { name: 'Weekly Share', folder: sampleRoot + 'weekly-share', command: 'npm run dev', url: 'http://localhost:4173', kind: 'Vite' },
  { name: 'Field Notes', folder: sampleRoot + 'field-notes', command: 'npm run dev', url: 'http://localhost:3100', kind: 'Next.js' },
  { name: 'Harbor Desk', folder: sampleRoot + 'harbor-desk', command: 'pnpm dev', url: 'http://localhost:3200', kind: 'Nuxt' },
]

const fixtures: Array<RepoDraft & { id: string }> = [
  { id: 'will', name: 'WILL&DONE', folder: sampleRoot + 'willanddone', command: 'npm run dev', url: 'http://localhost:3000' },
  { id: 'kintai', name: '勤怠 AutoFill', folder: sampleRoot + 'kintai-autofill', command: 'npm run dev', url: 'http://localhost:5173' },
  { id: 'pickles', name: 'Pickles', folder: sampleRoot + 'pickles', command: 'npm run dev', url: 'http://localhost:4321' },
]

const initialLogs: NewLog[] = [
  { source: 'steve', text: '› npm run dev', tone: 'command' },
  { source: 'stdout', text: '  willanddone@0.1.0 dev' },
  { source: 'stdout', text: '  next dev' },
  { source: 'stdout', text: '' },
  { source: 'stdout', text: '  ▲ Next.js 14.2.5' },
  { source: 'stdout', text: '  - Local:   http://localhost:3000' },
  { source: 'stdout', text: '' },
  { source: 'stdout', text: '  ✓ Ready in 1.8s', tone: 'success' },
  { source: 'stdout', text: '  ○ Compiling / ...' },
  { source: 'stdout', text: '  ✓ Compiled / in 482 ms', tone: 'success' },
  { source: 'stdout', text: '  GET / 200 in 63 ms' },
]

function overview(draft: RepoDraft, id: string): Project {
  return { ...draft, id, status: 'stopped', portState: 'free', httpState: 'idle', runId: 0, detail: '', browserFailed: false, logs: [] }
}

function folderKey(folder: string) {
  return folder.trim().replaceAll('/', '\\').replace(/\\+$/, '').toLowerCase()
}

function validateDraft(draft: RepoDraft): RepoDraft {
  const clean = { name: draft.name.trim(), folder: draft.folder.trim(), command: draft.command.trim(), url: draft.url.trim() }
  if (!clean.name || !clean.folder || !clean.command || !clean.url) throw new Error('Choose a folder and complete all fields.')
  let url: URL
  try { url = new URL(clean.url) } catch { throw new Error('Enter a valid local URL, for example http://localhost:5173.') }
  if (!['http:', 'https:'].includes(url.protocol) || !['localhost', '127.0.0.1', '[::1]'].includes(url.hostname) || url.username || url.password) {
    throw new Error('Use an HTTP or HTTPS URL on localhost, 127.0.0.1, or [::1].')
  }
  return { ...clean, url: url.origin + (url.pathname === '/' && !url.search && !url.hash ? '' : url.pathname + url.search + url.hash) }
}

export function readMockOptions(search: string): MockOptions {
  const params = new URLSearchParams(search)
  const values: Scenario[] = ['normal', 'conflict', 'failure', 'timeout', 'browser-failure']
  const requested = params.get('scenario') as Scenario | null
  return {
    scenario: requested && values.includes(requested) ? requested : 'normal',
    speed: params.get('speed') === 'fast' ? 0.2 : 1,
    projects: params.get('projects') === 'many' ? 24 : 3,
  }
}

class MockService implements SteveService {
  private static readonly orderKey = 'steve.mock.repository-order'
  readonly folderChoices = sampleChoices
  private projects = new Map<string, Project>()
  private listeners = new Set<(snapshot: Snapshot) => void>()
  private ready = false
  private notice?: Notice
  private sequence = 0
  private runSequence = 0
  private initialized?: Promise<void>
  private activity = new Map<string, ReturnType<typeof setInterval>>()

  constructor(private options: MockOptions) {}

  subscribe(listener: (snapshot: Snapshot) => void) {
    this.listeners.add(listener)
    listener(this.snapshot())
    return () => { this.listeners.delete(listener) }
  }

  initialize() {
    this.initialized ??= new Promise<void>((resolve) => {
      this.after(540, () => {
        fixtures.forEach(({ id, ...draft }) => this.projects.set(id, overview(draft, id)))
        for (let index = fixtures.length; index < this.options.projects; index++) {
          const number = index + 1
          const id = 'sample-' + number
          this.projects.set(id, overview({
            name: 'Sample Project ' + number, folder: sampleRoot + id,
            command: 'npm run dev', url: 'http://localhost:' + (5000 + number),
          }, id))
        }
        this.restoreOrder()
        this.patch('will', { status: 'running', portState: 'managed', httpState: 'ready', runId: ++this.runSequence, logs: this.entries(initialLogs) })
        this.ready = true
        this.publish()
        this.startActivity('will', this.runSequence)
        resolve()
      })
    })
    return this.initialized
  }

  inspectFolder(name: string) {
    const safe = name.replace(/[<>:"/\\|?*\x00-\x1f]/g, '').trim().slice(0, 70)
    const known = sampleChoices.find(choice => folderKey(choice.folder).endsWith('\\' + safe.toLowerCase()))
    return known ?? {
      name: safe || 'New Project',
      folder: sampleRoot + (safe || 'new-project'),
      command: 'npm run dev', url: 'http://localhost:5173', kind: 'Sample folder',
    }
  }

  async save(draft: RepoDraft, id?: string) {
    const clean = validateDraft(draft)
    const existing = id ? this.projects.get(id) : undefined
    if (existing && isActive(existing.status)) throw new Error('Stop this project before editing it.')
    if ([...this.projects.values()].some(project => project.id !== id && folderKey(project.folder) === folderKey(clean.folder))) {
      throw new Error('This folder is already registered.')
    }
    const key = existing?.id ?? 'repo-' + ++this.sequence
    this.projects.set(key, existing
      ? { ...existing, ...clean, status: 'stopped', portState: 'free', httpState: 'idle', detail: '', browserFailed: false }
      : overview(clean, key))
    this.publish()
    return key
  }

  async remove(id: string) {
    const project = this.projects.get(id)
    if (!project || isActive(project.status)) return
    this.projects.delete(id)
    this.publish()
  }

  async reorder(id: string, target: string) {
    const ids = [...this.projects.keys()]
    const from = ids.indexOf(id)
    const to = ids.indexOf(target)
    if (from < 0 || to < 0) throw new Error('The repository list changed. Try again.')
    if (from === to) return
    ids.splice(from, 1)
    ids.splice(to, 0, id)
    localStorage.setItem(MockService.orderKey, JSON.stringify(ids))
    this.applyOrder(ids)
    this.publish()
  }

  private restoreOrder() {
    try {
      const saved: unknown = JSON.parse(localStorage.getItem(MockService.orderKey) ?? '[]')
      if (Array.isArray(saved)) this.applyOrder(saved.filter(id => typeof id === 'string'))
    } catch {
      // The sample order remains usable when site storage is unavailable.
    }
  }

  private applyOrder(ids: string[]) {
    const order = new Set([...ids, ...this.projects.keys()])
    const projects = new Map<string, Project>()
    for (const id of order) {
      const project = this.projects.get(id)
      if (project) projects.set(id, project)
    }
    this.projects = projects
  }

  start(id: string) {
    const project = this.projects.get(id)
    if (!project || isActive(project.status)) return
    if (project.portState === 'inUse' || this.portInUse(project)) return
    this.startRun(project)
  }

  private startRun(project: Project, restarted = false) {
    const { id } = project
    const runId = ++this.runSequence
    this.patch(id, { runId, status: 'starting', portState: 'free', httpState: 'waiting', detail: 'Starting process', browserFailed: false }, [
      ...(restarted ? [{ source: 'steve' as const, text: '  Process stopped.' }] : []),
      { source: 'steve', text: '› ' + project.command, tone: 'command' },
    ])

    this.after(470, () => {
      if (!this.isStarting(id, runId)) return
      if (this.options.scenario === 'conflict' || this.portInUse(project)) {
        this.portConflict(project)
        return
      }
      if (this.options.scenario === 'failure') {
        this.startError(id, 'The start command exited with code 1.')
        return
      }
      this.patch(id, { detail: 'Waiting for server' }, [
        { source: 'stdout', text: '  Initializing development server…' },
        { source: 'stdout', text: '  - Local:   ' + project.url },
        { source: 'steve', text: '  Waiting for an HTTP response…' },
      ])
    })

    // A readiness notification may arrive after Cancel or a newer run.
    this.after(1720, () => {
      if (!this.isStarting(id, runId) || this.options.scenario === 'timeout') return
      if (this.portInUse(project)) { this.portConflict(project); return }
      this.patch(id, { status: 'running', portState: 'managed', httpState: 'ready', detail: '' }, [
        { source: 'stdout', text: '  ✓ Server ready', tone: 'success' },
        { source: 'stdout', text: '  GET / 200 in 38 ms', tone: 'success' },
      ])
      this.requestBrowser(id, runId, true)
      this.startActivity(id, runId)
    })

    if (this.options.scenario === 'timeout') {
      this.after(2850, () => {
        if (this.isStarting(id, runId)) this.startError(id, 'Startup timed out waiting for ' + project.url + '.')
      })
    }
  }

  stop(id: string) {
    const project = this.projects.get(id)
    if (!project || (project.status !== 'running' && project.status !== 'starting')) return
    this.stopRun(project)
  }

  restart(project: Project) {
    const current = this.projects.get(project.id)
    if (current?.status !== 'running' || current.runId !== project.runId) {
      throw new Error('The running session changed. Open its actions and try again.')
    }
    this.stopRun(current, true)
  }

  private stopRun(project: Project, restart = false) {
    const { id, runId } = project
    const detail = restart ? 'Stopping server for restart'
      : project.status === 'starting' ? 'Cancelling startup' : 'Stopping server'
    const interval = this.activity.get(id)
    if (interval !== undefined) clearInterval(interval)
    this.activity.delete(id)
    this.patch(id, { runId, status: 'stopping', detail, browserFailed: false }, [
      { source: 'steve', text: '  ' + detail + '…', tone: 'warning' },
    ])
    this.after(650, () => {
      const current = this.projects.get(id)
      if (current?.runId !== runId || current.status !== 'stopping') return
      if (restart) { this.startRun(current, true); return }
      this.patch(id, { status: 'stopped', portState: 'free', httpState: 'idle', detail: '' }, [{ source: 'steve', text: '  Process stopped.' }])
    })
  }

  open(id: string) {
    const project = this.projects.get(id)
    if (project?.status === 'running') this.requestBrowser(id, project.runId, false)
  }

  openTerminal(id: string) {
    const project = this.projects.get(id)
    if (project) this.showNotice('External terminal simulated', project.folder)
  }

  openInEditor(id: string) {
    const project = this.projects.get(id)
    if (project) this.showNotice('VS Code open simulated', project.folder)
  }

  clearLogs(id: string) {
    this.patch(id, { logs: [] })
  }

  private after(time: number, action: () => void) {
    setTimeout(action, Math.round(time * this.options.speed))
  }

  private snapshot(): Snapshot {
    const projects = [...this.projects.values()].map(project =>
      project.portState === 'free' && this.portInUse(project)
        ? { ...project, portState: 'inUse' as const }
        : project,
    )
    return { ready: this.ready, projects, notice: this.notice }
  }

  private publish() {
    const snapshot = this.snapshot()
    this.listeners.forEach(listener => listener(snapshot))
  }

  private entries(logs: NewLog[]): LogEntry[] {
    const time = new Intl.DateTimeFormat('en-GB', { hour: '2-digit', minute: '2-digit', second: '2-digit' }).format(new Date())
    return logs.map(log => ({ ...log, id: ++this.sequence, time }))
  }

  private patch(id: string, fields: Partial<Project>, logs: NewLog[] = []) {
    const project = this.projects.get(id)
    if (!project) return
    const history = logs.length ? [...project.logs, ...this.entries(logs)].slice(-800) : project.logs
    this.projects.set(id, { ...project, logs: history, ...fields })
    this.publish()
  }

  private showNotice(title: string, detail: string, tone?: Notice['tone']) {
    this.notice = { id: ++this.sequence, title, detail, tone }
    this.publish()
  }

  private isStarting(id: string, runId: number) {
    const project = this.projects.get(id)
    return project?.runId === runId && project.status === 'starting'
  }

  private portInUse(project: Project) {
    const portOf = (address: string) => {
      const url = new URL(address)
      return url.port || (url.protocol === 'https:' ? '443' : '80')
    }
    const port = portOf(project.url)
    return [...this.projects.values()].some(other => other.id !== project.id
      && other.portState === 'managed' && portOf(other.url) === port)
  }

  private portConflict(project: Project) {
    const detail = 'Port already in use at ' + project.url + '.'
    this.patch(project.id, {
      status: 'stopped', portState: this.options.scenario === 'conflict' ? 'inUse' : 'free',
      httpState: 'idle', detail: '',
    }, [{ source: 'stderr', text: '  ' + detail, tone: 'error' }])
  }

  private startError(id: string, detail: string) {
    this.patch(id, { status: 'error', portState: 'free', httpState: 'idle', detail }, [{ source: 'stderr', text: '  ' + detail, tone: 'error' }])
  }

  private requestBrowser(id: string, runId: number, automatic: boolean) {
    const project = this.projects.get(id)
    if (project?.runId !== runId || project.status !== 'running') return
    if (automatic && this.options.scenario === 'browser-failure') {
      this.patch(id, { browserFailed: true }, [
        { source: 'stderr', text: '  Browser launch failed. Use Open to try again.', tone: 'error' },
      ])
      this.showNotice('Could not open browser', project.url, 'error')
      return
    }
    this.patch(id, { browserFailed: false }, [
      { source: 'steve', text: '  Browser open simulated · ' + project.url, tone: 'success' },
    ])
    this.showNotice('Browser open simulated', project.url)
  }

  private startActivity(id: string, runId: number) {
    const interval = setInterval(() => {
      const project = this.projects.get(id)
      if (project?.status !== 'running' || project.runId !== runId) {
        clearInterval(interval)
        return
      }
      this.patch(id, {}, [{ source: 'stdout', text: '  GET / 200 in 24 ms' }])
    }, Math.max(1000, 3100 * this.options.speed))
    this.activity.set(id, interval)
  }
}

export function createMockService(options: MockOptions): SteveService {
  return new MockService(options)
}
